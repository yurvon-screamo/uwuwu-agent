#!/usr/bin/env bash
# PG-тесты вики/поиска (uwuwu#2216) против локального pgvector/pgvector:pg18.
# Каждый тест создаёт свою БД на этом инстансе; боевой инстанс не трогается.
# Без аргументов гоняет PG-наборы семантики; аргументы пробрасываются в cargo test.
# Лимиты прогона (#2794): PG_TEST_TIMEOUT (секунды, дефолт 1800),
# PG_TEST_ULIMIT_V (KiB виртуальной памяти на процесс, дефолт 8388608),
# PG_TEST_NO_LIMIT=1 — снять оба лимита осознанно.
# Потолок параллельности (#2907): ulimit -v ограничивает один процесс, а не
# сумму параллельных rustc. PG_TEST_JOBS — одновременных задач сборки
# (CARGO_BUILD_JOBS, дефолт 4), PG_TEST_TEST_THREADS — потоков теста
# (дефолт 4). Явно заданный CARGO_BUILD_JOBS или свой --test-threads в
# аргументах сильнее дефолта (свой `--` в аргументах отключает и дефолтный
# --test-threads: потолок прогона тогда задаёт только CARGO_BUILD_JOBS);
# PG_TEST_NO_LIMIT=1 снимает оба потолка.
set -euo pipefail

NAME="uwuwu-pg-test-$$"
IMAGE="pgvector/pgvector:pg18"
EXPLICIT_PORT="${PG_TEST_PORT:-}"
PORT=""
RUN_ERROR=""

if command -v podman >/dev/null 2>&1 && podman info >/dev/null 2>&1; then
  ENGINE=podman
elif command -v docker >/dev/null 2>&1; then
  ENGINE=docker
else
  echo "pg-test.sh: нужен podman или docker" >&2
  exit 2
fi

cleanup() {
  "$ENGINE" rm -f "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# Порт: PG_TEST_PORT задан — фиксированно он, без проб (не поднялся — громкий отказ);
# не задан и 55432 свободен — прежний порт; 55432 занят (чужой процесс/прошлый
# контейнер, параллельный запуск) — свободный выбирает движок, гонки пробы нет.
port_occupied() {
  (exec 3<>"/dev/tcp/127.0.0.1/$1") >/dev/null 2>&1
}

run_container() {
  local spec="$1" out
  if out=$("$ENGINE" run -d --name "$NAME" -e POSTGRES_PASSWORD=testpass"123" \
    -p "$spec" "$IMAGE" 2>&1 >/dev/null); then
    return 0
  fi
  RUN_ERROR="$out"
  printf '%s\n' "$out" >&2
  return 1
}

start_random_port() {
  run_container "127.0.0.1::5432" || return 1
  local mapped
  mapped=$("$ENGINE" port "$NAME" 5432 2>/dev/null | grep '^127\.0\.0\.1:' | head -n 1 || true)
  PORT="${mapped##*:}"
  case "$PORT" in
    (*[!0-9]* | '')
      echo "pg-test.sh: движок $ENGINE не отдал порт контейнера $NAME (port: ${mapped:-пусто})" >&2
      return 1
      ;;
  esac
}

if [ -n "$EXPLICIT_PORT" ]; then
  PORT="$EXPLICIT_PORT"
  if ! run_container "127.0.0.1:$PORT:5432"; then
    echo "pg-test.sh: не удалось поднять контейнер на заданном PG_TEST_PORT=$PORT" >&2
    exit 1
  fi
elif port_occupied 55432; then
  echo "pg-test.sh: порт 55432 занят — движок выберет свободный" >&2
  if ! start_random_port; then
    echo "pg-test.sh: движок не выбрал свободный порт" >&2
    exit 1
  fi
elif run_container "127.0.0.1:55432:5432"; then
  PORT=55432
elif grep -qiE 'already in use|already allocated' <<<"$RUN_ERROR"; then
  echo "pg-test.sh: порт 55432 заняли между пробой и запуском — движок выберет свободный" >&2
  cleanup
  if ! start_random_port; then
    echo "pg-test.sh: движок не выбрал свободный порт" >&2
    exit 1
  fi
else
  echo "pg-test.sh: не удалось поднять контейнер на порту 55432" >&2
  exit 1
fi
echo "pg-test.sh: engine=$ENGINE container=$NAME port=$PORT" >&2

# Ждём готовности: pg_isready внутри контейнера (клиента на хосте может не быть).
for _ in $(seq 1 60); do
  if "$ENGINE" exec "$NAME" pg_isready -U postgres >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
"$ENGINE" exec "$NAME" pg_isready -U postgres >/dev/null

export TEST_DATABASE_URL="postgres://postgres:testpass123@127.0.0.1:$PORT/postgres"
cd "$(dirname "$0")/.."
# Лимит дочернему прогону (#2794): процессы агента делят cgroup с
# opencode-serve — безлимитный зависший или бесконечно растущий тест
# кладёт serve OOM-киллом со всеми сессиями машины. Дефолты env —
# PG_TEST_TIMEOUT / PG_TEST_ULIMIT_V выше в шапке; 8 GiB замерен
# 20.12.2026: сборка тест-таргетов usecase/server и прогон бинаря
# проходят с запасом (бинарь укладывается в ≤2 GiB). Потолок параллельности
# (PG_TEST_JOBS / PG_TEST_TEST_THREADS, #2907): дефолт 4/4 замерен
# 31.12.2026 на kisa (16 ядер, 30 ГБ, сборка PG-набора с CARGO_BUILD_JOBS=4,
# сэмпл rustc каждые 2 с) — окно одновременных rustc и их RSS в отчёте #2907.
run_cargo_test() {
  if [ "${PG_TEST_NO_LIMIT:-0}" = "1" ]; then
    cargo test "$@"
  else
    # shellcheck disable=SC2016 # одинарные кавычки намеренно: $1/$@ — аргументы bash -c, не внешние
    # shellcheck disable=SC2016 # одинарные кавычки намеренно: $@/$2/$3 — аргументы bash -c, не внешние
    timeout "${PG_TEST_TIMEOUT:-1800}" bash -c 'ulimit -v "$1"; shift; export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$1}" PG_TEST_TEST_THREADS="$2"; shift 2
      for a in "$@"; do [ "$a" = "--" ] && exec cargo test "$@"; done
      exec cargo test "$@" -- --test-threads "$PG_TEST_TEST_THREADS"' _ "${PG_TEST_ULIMIT_V:-8388608}" "${PG_TEST_JOBS:-4}" "${PG_TEST_TEST_THREADS:-4}" "$@"
  fi
}
if [ "$#" -eq 0 ]; then
  run_cargo_test --test search_pg_scan --test search_pg_reindex --test semantic_contract --test semantic_comments --test semantic_slug_escape --test semantic_fts_honesty --test wiki_pg_contract --test migrations_matrix --test migrations_filled_upgrade --test wiki_route_pg
else
  run_cargo_test "$@"
fi

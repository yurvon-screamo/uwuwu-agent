#!/usr/bin/env bash
# shellcheck disable=SC2030,SC2031 # exports в ( ) — намеренная изоляция env каждого кейса
# pg-test.test.sh — поведенческий пин лимитов прогона pg-test.sh (#2794):
# оба вызова cargo test идут через run_cargo_test (timeout + ulimit -v
# по умолчанию; PG_TEST_NO_LIMIT=1 снимает оба); аргументы пробрасываются
# как раньше; зависший прогон умирает по timeout, а не висит до OOM.
# Движок и cargo — стабы в PATH временного каталога: контейнер не нужен.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$SCRIPT_DIR/pg-test.sh"
FAILURES=0
WORK=""

cleanup() {
  [ -n "$WORK" ] && rm -rf "$WORK"
}
trap cleanup EXIT

check() {
  local desc="$1" expected="$2" actual="$3"
  if [ "$actual" = "$expected" ]; then
    echo "ok: $desc"
  else
    echo "FAIL: $desc"
    echo "  expected: $expected"
    echo "  actual:   $actual"
    FAILURES=$((FAILURES + 1))
  fi
}

setup_stubs() {
  WORK="$(mktemp -d)"
  mkdir -p "$WORK/bin"
  # podman: info падает — выбор движка уходит в docker-стаб.
  printf '#!/usr/bin/env bash\nexit 1\n' > "$WORK/bin/podman"
  cat > "$WORK/bin/docker" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  info) exit 0 ;;
  run) echo stub-container-id; exit 0 ;;
  exec) exit 0 ;;
  rm) exit 0 ;;
  port) echo "127.0.0.1:55499"; exit 0 ;;
  *) exit 0 ;;
esac
EOF
  cat > "$WORK/bin/cargo" <<'EOF'
#!/usr/bin/env bash
{
  echo "args:$*"
  echo "ulimit_v:$(ulimit -v)"
  echo "jobs:${CARGO_BUILD_JOBS:-unset}"
} >> "$CARGO_STUB_LOG"
sleep "${STUB_SLEEP:-0}"
EOF
  chmod +x "$WORK/bin/podman" "$WORK/bin/docker" "$WORK/bin/cargo"
}

setup_stubs
LOG="$WORK/cargo.log"
: > "$LOG"

# Дефолт: дефолтный PG-набор проброшен, ulimit -v применён по умолчанию.
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499
  bash "$SCRIPT"
) >/dev/null 2>&1
check "дефолтный PG-набор проброшен в cargo test" \
  "args:test --test search_pg_scan --test search_pg_reindex --test semantic_contract --test semantic_comments --test semantic_slug_escape --test semantic_fts_honesty --test wiki_pg_contract --test migrations_matrix --test migrations_filled_upgrade --test wiki_route_pg -- --test-threads 4" \
  "$(head -n 1 "$LOG")"
check "ulimit -v применён по умолчанию (8388608 KiB)" \
  "ulimit_v:8388608" "$(sed -n 2p "$LOG")"

# Потолок параллельности по умолчанию (#2907): 4 задачи сборки, 4 потока теста.
: > "$LOG"
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499
  unset CARGO_BUILD_JOBS
  bash "$SCRIPT" --test wiki_route_pg
) >/dev/null 2>&1
check "args: дефолтный --test-threads добавлен" \
  "args:test --test wiki_route_pg -- --test-threads 4" "$(head -n 1 "$LOG")"
check "jobs: дефолт CARGO_BUILD_JOBS=4" "jobs:4" "$(sed -n 3p "$LOG")"

# Явный env сильнее дефолта; свой --test-threads в аргументах не дублируется.
: > "$LOG"
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499
  export CARGO_BUILD_JOBS=7 PG_TEST_TEST_THREADS=9
  bash "$SCRIPT" --test wiki_route_pg -- --test-threads 2
) >/dev/null 2>&1
check "args: свой --test-threads не дублируется" \
  "args:test --test wiki_route_pg -- --test-threads 2" "$(head -n 1 "$LOG")"
check "jobs: явный CARGO_BUILD_JOBS сильнее дефолта" "jobs:7" "$(sed -n 3p "$LOG")"
: > "$LOG"
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499 PG_TEST_JOBS=6 PG_TEST_TEST_THREADS=9
  unset CARGO_BUILD_JOBS
  bash "$SCRIPT" --test wiki_route_pg
) >/dev/null 2>&1
check "jobs: PG_TEST_JOBS задаёт дефолт" "jobs:6" "$(sed -n 3p "$LOG")"
check "args: PG_TEST_TEST_THREADS сильнее дефолта" \
  "args:test --test wiki_route_pg -- --test-threads 9" "$(head -n 1 "$LOG")"

# PG_TEST_NO_LIMIT=1: лимит снят, аргументы проброшены как раньше.
: > "$LOG"
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499 PG_TEST_NO_LIMIT=1
  bash "$SCRIPT" --lib some_filter
) >/dev/null 2>&1
check "args проброшены при NO_LIMIT" "args:test --lib some_filter" "$(head -n 1 "$LOG")"
check "ulimit снят при NO_LIMIT" "ulimit_v:unlimited" "$(sed -n 2p "$LOG")"
check "потолок параллельности снят при NO_LIMIT (jobs не задан)" "jobs:unset" "$(sed -n 3p "$LOG")"
check "потолок параллельности снят при NO_LIMIT (без --test-threads)" "0" \
  "$(grep -c -- '--test-threads' "$LOG" || true)"

# Таймаут убивает зависший прогон (exit 124), а не ждёт STUB_SLEEP.
: > "$LOG"
start=$(date +%s)
(
  export PATH="$WORK/bin:$PATH" CARGO_STUB_LOG="$LOG" PG_TEST_PORT=55499 PG_TEST_TIMEOUT=2 STUB_SLEEP=30
  bash "$SCRIPT"
) >/dev/null 2>&1
rc=$?
elapsed=$(( $(date +%s) - start ))
check "зависший прогон убит по timeout (124)" "124" "$rc"
if [ "$elapsed" -lt 25 ]; then
  echo "ok: таймаут сработал быстро (${elapsed}s < 25s)"
else
  echo "FAIL: таймаут не сработал быстро (${elapsed}s)"
  FAILURES=$((FAILURES + 1))
fi

# Отключаемая переменная задокументирована в шапке скрипта.
check "PG_TEST_NO_LIMIT задокументирован в шапке" "yes" \
  "$([ "$(head -n 18 "$SCRIPT" | grep -c 'PG_TEST_NO_LIMIT')" -ge 1 ] && echo yes)"
check "PG_TEST_JOBS задокументирован в шапке" "1" \
  "$(head -n 18 "$SCRIPT" | grep -c 'PG_TEST_JOBS' || true)"

if [ "$FAILURES" -ne 0 ]; then
  echo "FAILURES: $FAILURES" >&2
  exit 1
fi
echo "pg-test.test.sh: все проверки пройдены"

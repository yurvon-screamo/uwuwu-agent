#!/usr/bin/env bash
# check-migration-numbers.test.sh — тесты гейта номера миграции (uwuwu#2488).
#
# Фикстуры — временные git-репозитории: база master с миграциями до V10,
# ветка задачи добавляет файлы каталога server/crates/server/migrations/.
# Контроли с двух сторон: нарушение (V9 ниже максимума базы, дубль номера,
# .sql вне шаблона) обязано краснеть; корректные ветки (V11 выше максимума,
# нет новых миграций, не-sql файл) обязаны проходить.
#
# Запуск: bash server/ops/check-migration-numbers.test.sh
# Выход: 0 — все проверки пройдены; 1 — есть провал.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$SCRIPT_DIR/check-migration-numbers.sh"
MIG_DIR="server/crates/server/migrations"
FAILURES=0
WORK=""

cleanup() {
  [ -n "$WORK" ] && rm -rf "$WORK"
}
trap cleanup EXIT

if [ ! -f "$SCRIPT" ]; then
  echo "FAIL: нет скрипта гейта: $SCRIPT" >&2
  exit 1
fi

# make_repo <имя> — репозиторий с базой master до V10; печать пути.
make_repo() {
  local dir="$WORK/$1"
  mkdir -p "$dir/$MIG_DIR"
  git -C "$dir" init -q -b master
  git -C "$dir" config user.email "gate@test.invalid"
  git -C "$dir" config user.name "gate test"
  git -C "$dir" config commit.gpgsign false
  local n
  for n in 1 2 3 4 5 6 7 8 9 10; do
    echo "-- migration $n" > "$dir/$MIG_DIR/V${n}__base.sql"
  done
  git -C "$dir" add -A
  git -C "$dir" commit -qm "base up to V10"
  git -C "$dir" checkout -qb feature
  printf '%s' "$dir"
}

# run_gate <repo> — гейт против master; печать: stdout+stderr, код — в REPO_CODE.
run_gate() {
  local repo="$1"
  OUT="$(cd "$repo" && bash "$SCRIPT" master 2>&1)"
  CODE=$?
}

check() {
  # check <имя> <ожидаемый код: pass|fail> <подстрока вывода или '-'>
  local name="$1" want="$2" needle="$3"
  local ok=1
  case "$want" in
    pass) [ "$CODE" -eq 0 ] || ok=0 ;;
    fail) [ "$CODE" -ne 0 ] || ok=0 ;;
  esac
  if [ "$needle" != "-" ] && ! grep -qF -- "$needle" <<< "$OUT"; then
    ok=0
  fi
  if [ "$ok" -eq 1 ]; then
    echo "PASS: $name"
  else
    FAILURES=$((FAILURES + 1))
    echo "FAIL: $name (код=$CODE, ожидалось $want)"
    printf '  вывод: %s\n' "$OUT"
  fi
}

WORK="$(mktemp -d "${TMPDIR:-/tmp}/migration-gate-test.XXXXXX")"

# 1. Красная фикстура инцидента #2444: ветка добавляет V9 при максимуме базы V10.
repo="$(make_repo below)"
echo "-- x" > "$repo/$MIG_DIR/V9__comment_channels.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "add V9 below base max"
run_gate "$repo"
check "V9 ниже максимума базы V10 краснеет" fail "V9__comment_channels.sql"
check "подсказка следующего свободного номера V11" fail "следующий свободный номер — V11"

# 1b. Граница равенства — ядро UC-1 («не выше максимума»): V10 при базе V10 краснеет.
repo="$(make_repo equal)"
echo "-- x" > "$repo/$MIG_DIR/V10__dup.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "add V10 equal to base max"
run_gate "$repo"
check "V10 равен максимуму базы V10 краснеет" fail "V10__dup.sql"

# 2. Новая миграция выше максимума базы проходит.
repo="$(make_repo above)"
echo "-- x" > "$repo/$MIG_DIR/V11__next.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "add V11"
run_gate "$repo"
check "V11 при максимуме базы V10 зелёная" pass -

# 3. Два новых файла с одним номером краснеют, даже если номер выше базы.
repo="$(make_repo dup)"
echo "-- a" > "$repo/$MIG_DIR/V14__a.sql"
echo "-- b" > "$repo/$MIG_DIR/V14__b.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "dup V14"
run_gate "$repo"
check "дубль номера внутри PR краснеет" fail "V14"

# 4. Без новых миграций — проход.
repo="$(make_repo none)"
echo "readme" > "$repo/README.md"
git -C "$repo" add -A && git -C "$repo" commit -qm "no migrations"
run_gate "$repo"
check "миграций нет — проход" pass -

# 5. .sql вне шаблона V<число>__<имя>.sql — громкий отказ: автор явно хотел
# миграцию, а refinery такой файл молча проигнорирует.
repo="$(make_repo offpattern)"
echo "-- x" > "$repo/$MIG_DIR/loose.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "off-pattern sql"
run_gate "$repo"
check ".sql вне шаблона краснеет" fail "loose.sql"

# 6. Не-sql файл в каталоге миграций гейтом игнорируется (refinery его не берёт).
repo="$(make_repo nonsql)"
echo "notes" > "$repo/$MIG_DIR/notes.txt"
git -C "$repo" add -A && git -C "$repo" commit -qm "add notes"
run_gate "$repo"
check "не-sql файл игнорируется" pass -

# 7. Две новые миграции выше максимума базы проходят обе.
repo="$(make_repo twoabove)"
echo "-- a" > "$repo/$MIG_DIR/V11__a.sql"
echo "-- b" > "$repo/$MIG_DIR/V12__b.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "add V11 and V12"
run_gate "$repo"
check "V11 и V12 при максимуме базы V10 зелёные" pass -

# 8. Подсказка пропускает номер, уже занятый новой миграцией ветки:
# база V10, ветка несёт V11 (валидную) и V9 (ниже базы) — свободный номер V12.
repo="$(make_repo hintskip)"
echo "-- a" > "$repo/$MIG_DIR/V11__a.sql"
echo "-- low" > "$repo/$MIG_DIR/V9__low.sql"
git -C "$repo" add -A && git -C "$repo" commit -qm "add V11 and V9 below base"
run_gate "$repo"
check "V9 ниже базы краснеет при занятом V11" fail "V9__low.sql"
check "подсказка пропускает занятый V11 к V12" fail "следующий свободный номер — V12"

# 9. Базовой ссылки нет (мелкий checkout без fetch) — отказ окружения, не тихий проход.
repo="$(make_repo nobase)"
OUT="$(cd "$repo" && bash "$SCRIPT" origin/no-such-base-branch 2>&1)"
CODE=$?
check "несуществующая база краснеет с именем ссылки" fail "базовая ссылка не найдена: origin/no-such-base-branch"

if [ "$FAILURES" -ne 0 ]; then
  echo "провалов: $FAILURES" >&2
  exit 1
fi
echo "все проверки гейта пройдены"

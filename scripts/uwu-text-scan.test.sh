#!/usr/bin/env bash
# uwu-text-scan.test.sh — тест контракта uwu-text-scan.mjs (uwuwu#2316, вариант #2191-А).
#
# Что пинит:
#   1. Чистый текст → exit 0 и пустой вывод; файл и stdin дают тот же результат.
#   2. Кана/иероглифы вне спанов, полноширинные формы, стык латиница-кириллица,
#      U+FFFD вне спанов → находки с точными координатами строка:колонка и кодпоинтом, exit 1.
#   3. Те же токены в кодовых спанах, фенсах и строках таблиц → exit 0 (исключения по умолчанию).
#   4. --strict снимает исключения: те же данные дают находки и exit 1.
#   5. Японские ключи фикстур в спанах → 0 (инстанс uwuwu#1998).
#   6. Отсутствующий файл и неизвестный аргумент → exit 2.
#   7. Живые носители AGENTS.md, README.md, agents/developer.md → 0 находок.
#   8. Границы маски (ревью-раунды 1–2): многострочный спан и тильдовый фенс
#      маскируются; строка таблицы без ведущей черты исключением не является
#      (принятый остаток контракта); колонка после астрального символа в
#      спане считается по кодпоинтам; незакрытая цепочка бэктиков — обычный
#      текст (находка в следующей строке), спан на двойных бэктиках
#      маскируется, фенс закрывает только маркер того же типа.
#   9. Достройка тестера (uwuwu#2316): обратный стык латиница-кириллица,
#      фенс с info-строкой, --strict через stdin, пустой вход, битый UTF-8
#      (U+FFFD из декодирования), -h и лишний позиционный аргумент.
#   10. Usage по argv[1] (uwuwu#2506): из чужого каталога подсказка содержит
#       фактический путь запуска скрипта, а не относительную форму из корня репозитория.
#   Счётчик итога гейтит каждый кейс: stdin-кейсы идут через run_stdin
#   напрямую (не пайплайном в фигурных скобках — иначе счётчики ok/bad
#   инкрементятся в подшелле и теряются, ревью-раунд 1 Common).
#
# Запуск: bash "$HOME/uwuwu-agent/scripts/uwu-text-scan.test.sh" (POSIX shell) или bash "$env:USERPROFILE\uwuwu-agent\scripts\uwu-text-scan.test.sh" (Windows PowerShell)   (node — системный, сети не требует)
set -uo pipefail

TEST_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT_UNDER_TEST="$TEST_DIR/uwu-text-scan.mjs"
REPO_ROOT="$(dirname "$TEST_DIR")"

PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "ok: $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL: $1"; }

SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT

# run_stdin <текст> <ожидаемый exit> <ожидаемая подстрока или «»> <метка>
# Текст — аргументом, вызов — в текущем шелле: счётчики не теряются в подшелле.
run_stdin() {
  local text="$1" want_rc="$2" want_sub="$3" label="$4"
  local out rc
  out=$(printf '%s\n' "$text" | node "$SCRIPT_UNDER_TEST" 2>&1); rc=$?
  if [ "$rc" -ne "$want_rc" ]; then
    bad "$label → ожидался exit $want_rc, получен $rc: $out"
    return
  fi
  if [ -n "$want_sub" ] && ! grep -qF "$want_sub" <<<"$out"; then
    bad "$label → нет подстроки «$want_sub»: $out"
    return
  fi
  ok "$label"
}

# run_file <файл> <ожидаемый exit> <подстрока> <метка> [доп. аргументы сканера]
run_file() {
  local file="$1" want_rc="$2" want_sub="$3" label="$4"; shift 4
  local out rc
  out=$(node "$SCRIPT_UNDER_TEST" "$@" "$file" 2>&1); rc=$?
  if [ "$rc" -ne "$want_rc" ]; then
    bad "$label → ожидался exit $want_rc, получен $rc: $out"
    return
  fi
  if [ -n "$want_sub" ] && ! grep -qF "$want_sub" <<<"$out"; then
    bad "$label → нет подстроки «$want_sub»: $out"
    return
  fi
  ok "$label"
}

# 1. чистый текст: stdin и файл
run_stdin 'Чистый русский текст, латиница ABC и цифры 123.' 0 "" "чистый stdin → exit 0 без вывода"
printf 'Чистый русский текст, латиница ABC и цифры 123.\n' > "$SANDBOX/clean.txt"
run_file "$SANDBOX/clean.txt" 0 "" "чистый файл → exit 0"

# 2. классы находок вне спанов, с координатами
printf 'текст カナ текст\n' > "$SANDBOX/kana.txt"
run_file "$SANDBOX/kana.txt" 1 ":1:7 U+30AB foreign-script" "кана вне спанов → U+30AB на 1:7, exit 1"
run_file "$SANDBOX/kana.txt" 1 ":1:8 U+30CA" "кана вне спанов → U+30CA на 1:8"

printf 'текст，текст\n' > "$SANDBOX/fullwidth.txt"
run_file "$SANDBOX/fullwidth.txt" 1 ":1:6 U+FF0C fullwidth" "полноширинная запятая → U+FF0C на 1:6, exit 1"

printf 'словоabc конец\n' > "$SANDBOX/junction.txt"
run_file "$SANDBOX/junction.txt" 1 ":1:5 U+043E-U+0061 script-junction" "стык кириллица-латиница → пара на 1:5, exit 1"

printf 'текст � конец\n' > "$SANDBOX/repl.txt"
run_file "$SANDBOX/repl.txt" 1 ":1:7 U+FFFD replacement-char" "U+FFFD вне спанов → находка на 1:7, exit 1"

# stdin даёт те же классы (без двойной эмиссии текста — инстанс origa#2100)
run_stdin 'текст カナ' 1 "<stdin>:1:7 U+30AB" "кана через stdin → 1:7, exit 1"

# 3. исключения по умолчанию: спаны, фенсы, строки таблиц
printf '`カナ，� тест` чисто\n' > "$SANDBOX/span.txt"
run_file "$SANDBOX/span.txt" 0 "" "токены в кодовом спане → exit 0"

printf '```\nカナ，�\n```\nчисто\n' > "$SANDBOX/fence.txt"
run_file "$SANDBOX/fence.txt" 0 "" "токены в фенсе → exit 0"

printf '| カナ | обычная таблица |\n' > "$SANDBOX/table.txt"
run_file "$SANDBOX/table.txt" 0 "" "токены в строке таблицы → exit 0 по умолчанию"

printf '`日本語キー` в спане\n' > "$SANDBOX/jpkey.txt"
run_file "$SANDBOX/jpkey.txt" 0 "" "японские ключи фикстур в спане → exit 0 (uwuwu#1998)"

# 3b. границы маски (ревью-раунд 1, Low): многострочный спан, тильдовый фенс,
# строка таблицы без ведущей черты — принятый остаток контракта, колонка
# после астрального символа в спане — по кодпоинтам.
printf '`строка один\nカナ，�\nстрока` чисто\n' > "$SANDBOX/multispan.txt"
run_file "$SANDBOX/multispan.txt" 0 "" "токены в многострочном спане → exit 0"

printf '~~~\nカナ，�\n~~~\nчисто\n' > "$SANDBOX/tildefence.txt"
run_file "$SANDBOX/tildefence.txt" 0 "" "токены в тильдовом фенсе → exit 0"

printf 'カナ | таблица без ведущей черты |\n' > "$SANDBOX/table-nolead.txt"
run_file "$SANDBOX/table-nolead.txt" 1 "U+30AB" "строка таблицы без ведущей черты → находка (принятый остаток)"

printf '`😀` カナ\n' > "$SANDBOX/astral.txt"
run_file "$SANDBOX/astral.txt" 1 ":1:5 U+30AB" "колонка после астрального символа в спане → 1:5 по кодпоинтам"

# 3c. парные спаны и тип маркера фенса (ревью-раунд 2): незакрытый бэктик не
# маскирует прозу, двойные бэктики — парный спан, чужой маркер фенс не закрывает.
printf 'текст `одинокий\nстрока カナ\n' > "$SANDBOX/unpaired.txt"
run_file "$SANDBOX/unpaired.txt" 1 ":2:8 U+30AB" "одиночный незакрытый бэктик → находка в следующей строке 2:8"

printf 'текст `одинокий カナ\n' > "$SANDBOX/unpaired-eof.txt"
run_file "$SANDBOX/unpaired-eof.txt" 1 "U+30AB" "незакрытый бэктик до конца входа → находка"

printf '``カナ，�`` чисто\n' > "$SANDBOX/doublespan.txt"
run_file "$SANDBOX/doublespan.txt" 0 "" "токены в спане на двойных бэктиках → exit 0"

printf '```\n~~~\nカナ，�\n```\nчисто\n' > "$SANDBOX/fence-mixed.txt"
run_file "$SANDBOX/fence-mixed.txt" 0 "" "тильды внутри бэктик-фенса его не закрывают → exit 0"

printf '~~~\n```\nカナ，�\n~~~\nчисто\n' > "$SANDBOX/fence-mixed2.txt"
run_file "$SANDBOX/fence-mixed2.txt" 0 "" "бэктики внутри тильдового фенса его не закрывают → exit 0"

# 4. --strict снимает исключения
run_file "$SANDBOX/span.txt" 1 "U+30AB" "--strict на спане → находки, exit 1" --strict
run_file "$SANDBOX/fence.txt" 1 "U+30AB" "--strict на фенсе → находки, exit 1" --strict
run_file "$SANDBOX/table.txt" 1 "U+30AB" "--strict на строке таблицы → находки, exit 1" --strict
run_file "$SANDBOX/repl.txt" 1 "U+FFFD" "--strict на U+FFFD вне спанов → находка" --strict

# 5. ошибки входа
node "$SCRIPT_UNDER_TEST" "$SANDBOX/no-such-file.txt" >/dev/null 2>&1
rc=$?; [ "$rc" -eq 2 ] && ok "отсутствующий файл → exit 2" || bad "отсутствующий файл → ожидался 2, получен $rc"
node "$SCRIPT_UNDER_TEST" --no-such-flag >/dev/null 2>&1
rc=$?; [ "$rc" -eq 2 ] && ok "неизвестный аргумент → exit 2" || bad "неизвестный аргумент → ожидался 2, получен $rc"
node "$SCRIPT_UNDER_TEST" --help >/dev/null 2>&1
rc=$?; [ "$rc" -eq 0 ] && ok "--help → exit 0" || bad "--help → ожидался 0, получен $rc"

# usage по argv[1]: из чужого каталога подсказка ведёт на фактический скрипт (uwuwu#2506)
out=$(cd "$SANDBOX" && node "$SCRIPT_UNDER_TEST" --help 2>&1); rc=$?
if [ "$rc" -eq 0 ] && grep -qF "usage: node $SCRIPT_UNDER_TEST [--strict] [file]" <<<"$out"; then
  ok "usage из чужого каталога → фактический путь скрипта (argv[1])"
else
  bad "usage из чужого каталога → ожидался argv[1] «$SCRIPT_UNDER_TEST», получен $rc: $out"
fi

# 5b. достройка тестера (uwuwu#2316): ветки и комбинации, не покрытые выше.
printf 'abcслово конец\n' > "$SANDBOX/junction-rev.txt"
run_file "$SANDBOX/junction-rev.txt" 1 ":1:3 U+0063-U+0441 script-junction" "стык латиница-кириллица → пара на 1:3, exit 1"

# shellcheck disable=SC2016 # одинарные кавычки намеренно: printf интерпретирует \n в формате
printf '```bash\nカナ，�\n```\nчисто\n' > "$SANDBOX/fence-info.txt"
run_file "$SANDBOX/fence-info.txt" 0 "" "фенс с info-строкой маскируется → exit 0"

printf 'битый \xff\xff байт\n' > "$SANDBOX/badutf8.bin"
run_file "$SANDBOX/badutf8.bin" 1 "U+FFFD replacement-char" "битый UTF-8 → U+FFFD-находка, exit 1"

# shellcheck disable=SC2016 # одинарные кавычки намеренно: printf интерпретирует \n в формате
out=$(printf '`カナ`\n' | node "$SCRIPT_UNDER_TEST" --strict 2>&1); rc=$?
if [ "$rc" -eq 1 ] && grep -qF "<stdin>:1:2 U+30AB" <<<"$out"; then
  ok "--strict через stdin → находка на 1:2, exit 1"
else
  bad "--strict через stdin → ожидался exit 1 и 1:2, получен $rc: $out"
fi

out=$(printf '' | node "$SCRIPT_UNDER_TEST" 2>&1); rc=$?
if [ "$rc" -eq 0 ] && [ -z "$out" ]; then
  ok "пустой stdin → exit 0 без вывода"
else
  bad "пустой stdin → ожидался exit 0 без вывода, получен $rc: $out"
fi

node "$SCRIPT_UNDER_TEST" -h >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ]; then ok "-h → exit 0"; else bad "-h → ожидался 0, получен $rc"; fi

printf 'чисто\n' > "$SANDBOX/two-a.txt"; printf 'чисто\n' > "$SANDBOX/two-b.txt"
node "$SCRIPT_UNDER_TEST" "$SANDBOX/two-a.txt" "$SANDBOX/two-b.txt" >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 2 ]; then ok "лишний позиционный аргумент → exit 2"; else bad "лишний позиционный аргумент → ожидался 2, получен $rc"; fi

# 6. живые носители — чисто
for carrier in AGENTS.md README.md agents/developer.md; do
  run_file "$REPO_ROOT/$carrier" 0 "" "носитель $carrier → exit 0"
done

echo "----"
echo "итог: $PASS ok, $FAIL FAIL"
[ "$FAIL" -eq 0 ]

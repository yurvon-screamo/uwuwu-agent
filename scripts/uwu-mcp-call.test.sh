#!/usr/bin/env bash
# uwu-mcp-call.test.sh — тест-сьют контракта scripts/uwu-mcp-call.sh (uwuwu#1852).
#
# Что пинит (поведение, не строки реализации):
#   1. check-режим: match → 0; mismatch/пустой env → 1 (stale-снимок); битый токен-конф → 2.
#      Ширина 12-символьной сверки закреплена с двух сторон: различие в позициях 2–12 ловит
#      сравнение УЖЕ 12 (мутант с меньшей шириной даёт ложный match), общий 12-префикс с
#      различием в 13+ ловит сравнение БОЛЬШЕ 12 (ложный mismatch).
#   2. Валидация входа call-режима ДО сети: аргументы не JSON-объект ('{bad', '[1,2]', 'null',
#      '"str"'), файл аргументов не найден, пустое значение токена в конфе, битые конфиги —
#      громкий exit 2, клиента (bunx) не зовёт.
#   3. JSONC-ридер URL-конфига: комментарии и хвостовые запятые снимаются, содержимое строк
#      ("x // y", "//" в URL) переживает нетронутым, строгий JSON проходит, битый JSONC — 2.
#   4. Полный call-флоу офлайн (внешний клиент — заглушка bunx на PATH): argv-контракт целиком
#      (пин Inspector первой строкой, --cli/--stored-auth-only/--method/--server/--tool-name),
#      маппинг имени (uwuwu_task_* → task_*), содержимое файловых и инлайн-аргументов доходит
#      до клиента дословно, url и bearer-токен в 0600 session config — токен НЕ в argv,
#      остатков uwu-mcp-call.* в TMPDIR нет — после успеха, после клиентского отказа (3/5)
#      и после TERM в середине вызова (трап дочищает после ребёнка), коды клиента проходят
#      насквозь (3/5, различитель — последняя строка stderr).
#   5. help: формы и содержимое (ключевые слова контракта на месте).
#   6. Живой прогон против реального сервера — только под UWUWU_E2E=1 (конвенция репо):
#      check → 0 и read-вызов task_get → 0 на боевых носителях.
#
# Запуск: bash scripts/uwu-mcp-call.test.sh   (сети не требует; node — системный)
# Выход: 0 — все пробы зелёные; 1 — есть провалы (список в stdout).
set -uo pipefail

TEST_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT_UNDER_TEST="$TEST_DIR/uwu-mcp-call.sh"

PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "ok: $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL: $1"; }
# rc-ассерт: ожидаемый код, фактический, метка
check_rc() {
  local want="$1" got="$2" label="$3"
  if [ "$got" -eq "$want" ]; then ok "$label"; else bad "$label → ожидался $want, получен $got"; fi
}

SANDBOX="$(mktemp -d)"
mkdir -p "$SANDBOX/shim" "$SANDBOX/tmp" "$SANDBOX/env.d"
trap 'rm -rf "$SANDBOX"' EXIT

# Заглушка bunx: официальный Inspector-клиент недоступен офлайн — внешняя зависимость
# подменяется стабом. Логирует argv и содержимое --config файла раздельными секциями,
# умеет спать (STUB_SLEEP — для сигнальной пробы), завершается кодом из $STUB_RC
# (по умолчанию 0), stderr из $STUB_STDERR.
cat > "$SANDBOX/shim/bunx" <<'STUB'
#!/usr/bin/env bash
if [ -n "${STUB_SLEEP:-}" ]; then sleep "$STUB_SLEEP"; fi
printf 'STUB argv:\n' >> "$STUB_LOG"
printf '%s\n' "$@" >> "$STUB_LOG"
i=0
for a in "$@"; do
  i=$((i+1))
  if [ "$a" = "--config" ]; then
    next=$((i+1))
    printf 'STUB config file:\n' >> "$STUB_LOG"
    cat "${!next}" >> "$STUB_LOG"
    printf 'STUB end config:\n' >> "$STUB_LOG"
  fi
done
if [ -n "${STUB_STDERR:-}" ]; then printf '%s\n' "$STUB_STDERR" >&2; fi
exit "${STUB_RC:-0}"
STUB
chmod +x "$SANDBOX/shim/bunx"

# Герметичный запуск: env -i снимает окружение вызывающего (в т.ч. его UWUWU_MCP_TOKEN),
# скрипту отдаётся только то, что передано в envs. Переменные передаются ДО '--'.
run_script() {
  local seen=0 a envs=() args=()
  for a in "$@"; do
    if [ "$seen" = 0 ]; then
      [ "$a" = "--" ] && { seen=1; continue; }
      envs+=("$a")
    else
      args+=("$a")
    fi
  done
  env -i PATH="$SANDBOX/shim:$PATH" HOME="$SANDBOX" TMPDIR="$SANDBOX/tmp" \
    STUB_LOG="$SANDBOX/stub.log" \
    ${STUB_RC:+STUB_RC=$STUB_RC} ${STUB_STDERR:+STUB_STDERR=$STUB_STDERR} \
    ${STUB_SLEEP:+STUB_SLEEP=$STUB_SLEEP} \
    "${envs[@]+"${envs[@]}"}" \
    bash "$SCRIPT_UNDER_TEST" ${args[@]+"${args[@]}"}
}

# Секции лога заглушки: argv (до STUB config file) и содержимое --config файла.
stub_argv()   { sed -n '1,/^STUB config file:$/p' "$SANDBOX/stub.log" | head -n -1; }
stub_config() { sed -n '/^STUB config file:$/,/^STUB end config:$/p' "$SANDBOX/stub.log" | grep -v '^STUB '; }
# значение после флага в argv (соседняя строка): argv_flag_value --tool-name
argv_flag_value() { grep -A1 -x -- "$1" <(stub_argv) | tail -1; }

leftover_count() {
  local n=0 f
  for f in "$SANDBOX/tmp"/uwu-mcp-call.*; do [ -e "$f" ] && n=$((n+1)); done
  printf '%s' "$n"
}

# Фикстуры носителей: валидные по умолчанию, тесты перезаписывают под кейс.
TOK_CONF="$SANDBOX/env.d/uwuwu-mcp.conf"
URL_CONF="$SANDBOX/opencode.json"
FIX_URL="https://mcp.example.invalid/mcp"
FIX_TOKEN="fixture-token-cafe1234"
printf 'UWUWU_MCP_TOKEN=%s\n' "$FIX_TOKEN" > "$TOK_CONF"
printf '{"mcp":{"servers":{"uwuwu":{"url":"%s"}}}}' "$FIX_URL" > "$URL_CONF"

write_url_conf() { printf '%s' "$1" > "$URL_CONF"; }
fresh_log()      { rm -f "$SANDBOX/stub.log"; }

# ---- 1. check-режим -------------------------------------------------------

# Дефолт токен-файла без env: $HOME/.config/environment.d — путь жив;
# изолированный HOME из run_script сюда подставляется, приватного дома в дельте нет.
mkdir -p "$SANDBOX/.config/environment.d"
printf 'UWUWU_MCP_TOKEN=%s\n' "$FIX_TOKEN" > "$SANDBOX/.config/environment.d/uwuwu-mcp.conf"
out=$(run_script UWUWU_MCP_TOKEN="$FIX_TOKEN" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 0 ] && grep -q "match" <<<"$out"; then
  ok "check: дефолт \$HOME/.config/environment.d без UWUWU_MCP_TOKEN_CONF → 0"
else
  bad "check: дефолт \$HOME → ожидался 0 с 'match', получен $rc: $out"
fi

out=$(run_script UWUWU_MCP_TOKEN="$FIX_TOKEN" UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 0 ] && grep -q "match" <<<"$out"; then
  ok "check: env == conf → exit 0"
else
  bad "check: env == conf → ожидался 0 с 'match', получен $rc: $out"
fi

out=$(run_script UWUWU_MCP_TOKEN=stale-token-deadbeef000 UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 1 ] && grep -q "MISMATCH" <<<"$out"; then
  ok "check: полностью чужой env → exit 1 с MISMATCH"
else
  bad "check: чужой env → ожидался 1 с MISMATCH, получен $rc: $out"
fi

# Ширина сверки (12 символов) — сторона «уже»: первый символ общий, различие в позициях 2–12.
# Живой скрипт обязан увидеть различие (exit 1); мутант со сравнением меньшей ширины дал бы match.
out=$(run_script UWUWU_MCP_TOKEN='Aaaaa-env-prefix-value' UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
printf 'UWUWU_MCP_TOKEN=Abbbb-conf-prefix-value\n' > "$TOK_CONF"
out2=$(run_script UWUWU_MCP_TOKEN='Aaaaa-env-prefix-value' UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc2=$?
printf 'UWUWU_MCP_TOKEN=%s\n' "$FIX_TOKEN" > "$TOK_CONF"
if [ "$rc2" -eq 1 ] && grep -q "MISMATCH" <<<"$out2"; then
  ok "check: различие в позициях 2–12 → exit 1 (сверка не уже 12 символов)"
else
  bad "check: различие в позициях 2–12 → ожидался 1, получен $rc2 (сверка сужена): $out2"
fi

# Ширина сверки — сторона «не более»: общий 12-символьный префикс, различие в 13+.
# Живой скрипт обязан признать match (exit 0); мутант с расширенной сверкой дал бы mismatch.
out=$(run_script UWUWU_MCP_TOKEN='SharedPrefix-aaaa' UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
printf 'UWUWU_MCP_TOKEN=SharedPrefix-bbbb\n' > "$TOK_CONF"
out2=$(run_script UWUWU_MCP_TOKEN='SharedPrefix-aaaa' UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc2=$?
printf 'UWUWU_MCP_TOKEN=%s\n' "$FIX_TOKEN" > "$TOK_CONF"
if [ "$rc2" -eq 0 ] && grep -q "match" <<<"$out2"; then
  ok "check: общий 12-символьный префикс → exit 0 (сверка не шире 12 символов)"
else
  bad "check: общий 12-префикс → ожидался 0, получен $rc2 (сверка расширена): $out2"
fi

out=$(run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 1 ] && grep -qi "empty" <<<"$out"; then
  ok "check: env без токена → exit 1"
else
  bad "check: env без токена → ожидался 1, получен $rc: $out"
fi

run_script UWUWU_MCP_TOKEN_CONF="$SANDBOX/no-such.conf" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check >/dev/null 2>&1
check_rc 2 $? "check: токен-конф отсутствует → exit 2"

printf 'UWUWU_MCP_TOKEN=x\n' > "$SANDBOX/noperm.conf"; chmod 000 "$SANDBOX/noperm.conf"
out=$(run_script UWUWU_MCP_TOKEN_CONF="$SANDBOX/noperm.conf" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check 2>&1); rc=$?
chmod 644 "$SANDBOX/noperm.conf"
if [ "$rc" -eq 2 ] && grep -q "not readable" <<<"$out"; then
  ok "check: токен-конф нечитаемый (000) → exit 2 с 'not readable'"
else
  bad "check: токен-конф 000 → ожидался 2 с 'not readable', получен $rc: $out"
fi

printf 'OTHER_VAR=y\n' > "$SANDBOX/noentry.conf"
run_script UWUWU_MCP_TOKEN_CONF="$SANDBOX/noentry.conf" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check >/dev/null 2>&1
check_rc 2 $? "check: в конфе нет записи UWUWU_MCP_TOKEN → exit 2"

printf 'UWUWU_MCP_TOKEN=\n' > "$SANDBOX/emptyval.conf"
run_script UWUWU_MCP_TOKEN_CONF="$SANDBOX/emptyval.conf" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check >/dev/null 2>&1
check_rc 2 $? "check: пустое значение токена в конфе → exit 2"

# ---- 2. валидация входа call-режима (до сети, клиент не зовётся) ----------

for shape in '{bad' '[1,2]' 'null' '"str"'; do
  fresh_log
  run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
    -- task_list "$shape" >/dev/null 2>&1
  rc=$?
  if [ "$rc" -eq 2 ] && [ ! -f "$SANDBOX/stub.log" ]; then
    ok "call: аргументы $shape → exit 2 до клиента"
  else
    bad "call: аргументы $shape → ожидался 2 и вызова заглушки нет, получен $rc"
  fi
done

run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list "$SANDBOX/missing-args.json" >/dev/null 2>&1
check_rc 2 $? "call: файл аргументов не найден → exit 2"

run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$SANDBOX/no-such-cfg.json" \
  -- task_list '{}' >/dev/null 2>&1
check_rc 2 $? "call: opencode-конфиг отсутствует → exit 2"

write_url_conf '{broken jsonc ((('
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list '{}' >/dev/null 2>&1
check_rc 2 $? "call: битый JSONC-конфиг → exit 2"

write_url_conf '{"mcp":{"servers":{"uwuwu":{"url":"https://ok.example.invalid/mcp"}}}}'
chmod 000 "$URL_CONF"
out=$(run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list '{}' 2>&1)
rc=$?
chmod 644 "$URL_CONF"
if [ "$rc" -eq 2 ] && grep -qi "not readable" <<<"$out"; then
  ok "call: URL-конфиг нечитаемый (000) → exit 2"
else
  bad "call: URL-конфиг 000 → ожидался 2 с 'not readable', получен $rc"
fi

# ---- 3. JSONC-ридер -------------------------------------------------------

jsonc_case() { # jsonc_case <описание> <содержимое конфига>
  local desc="$1" body="$2"
  write_url_conf "$body"
  run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
    -- task_list '{}' >/dev/null 2>&1
  check_rc 0 $? "jsonc: $desc (URL прочитан)"
}
jsonc_case "комментарии и хвостовая запятая снимаются" \
  '{ // comment
  "mcp": { /* block */ "servers": { "uwuwu": { "url": "https://mcp.example.invalid/mcp", "type": "remote", }, }, },
}'
jsonc_case 'значение "x // y" не рвётся' \
  '{"mcp":{"servers":{"uwuwu":{"url":"https://mcp.example.invalid/mcp","note":"x // y"}}}}'
jsonc_case '"//" внутри URL не считается комментарием' \
  '{"mcp":{"servers":{"uwuwu":{"url":"https://mcp.example.invalid/mcp?x=a//b"}}}}'
jsonc_case "строгий JSON проходит как есть" \
  '{"mcp":{"servers":{"uwuwu":{"url":"https://mcp.example.invalid/mcp"}}}}'

# ---- 4. полный call-флоу офлайн (заглушка bunx) ---------------------------

write_url_conf "{\"mcp\":{\"servers\":{\"uwuwu\":{\"url\":\"$FIX_URL\"}}}}"

fresh_log
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- uwuwu_task_list '{"project":"uwuwu"}' >/dev/null 2>&1
rc=$?
# argv-контракт вызова клиента: пин Inspector первой строкой + весь набор флагов.
expected_argv_ok=1
[ "$(stub_argv | sed -n '2p')" = "@modelcontextprotocol/inspector@2.17.0" ] || expected_argv_ok=0
grep -qx -- '--cli' <(stub_argv) || expected_argv_ok=0
grep -qx -- '--stored-auth-only' <(stub_argv) || expected_argv_ok=0
[ "$(argv_flag_value --method)" = "tools/call" ] || expected_argv_ok=0
[ "$(argv_flag_value --server)" = "uwuwu" ] || expected_argv_ok=0
[ "$(argv_flag_value --tool-name)" = "task_list" ] || expected_argv_ok=0
grep -qx 'task_list' <(stub_argv) || expected_argv_ok=0
if [ "$rc" -eq 0 ] && [ "$expected_argv_ok" -eq 1 ]; then
  ok "call: argv-контракт целиком (пин 2.17.0, --cli/--stored-auth-only/--method/--server/--tool-name), префикс снят, exit 0"
else
  bad "call: argv-контракт нарушен (rc=$rc): $(stub_argv | head -8)"
fi

if grep -q 'Bearer '"$FIX_TOKEN" <(stub_config) \
  && ! grep -q "$FIX_TOKEN" <(stub_argv); then
  ok "call: токен в --config файле (Bearer) и отсутствует в argv"
else
  bad "call: токен не в конфиге заглушки или протёк в argv"
fi

if grep -q "\"url\": \"$FIX_URL\"" <(stub_config); then
  ok "call: url из opencode-конфига доезжает в клиентский конфиг дословно"
else
  bad "call: url в клиентском конфиге пуст/чужой: $(stub_config | head -6)"
fi

if [ "$(argv_flag_value --tool-args-json)" = '{"project":"uwuwu"}' ]; then
  ok "call: инлайн-аргументы доходят до клиента дословно"
else
  bad "call: инлайн-аргументы не дошли до заглушки: $(stub_argv | tail -4)"
fi

# Позитив файловых аргументов: содержимое файла доходит дословно (не фиктив).
fresh_log
printf '{"project":"uwuwu-file","limit":5}' > "$SANDBOX/args.json"
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list "$SANDBOX/args.json" >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ] && [ "$(argv_flag_value --tool-args-json)" = '{"project":"uwuwu-file","limit":5}' ]; then
  ok "call: файловые аргументы — содержимое файла доходит до клиента дословно, exit 0"
else
  bad "call: файловые аргументы → ожидалось дословное содержимое и exit 0, rc=$rc, хвост argv: $(stub_argv | tail -4)"
fi

fresh_log
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ] && [ "$(argv_flag_value --tool-args-json)" = '{}' ]; then
  ok "call: без аргументов клиент получает {} (stdin не tty)"
else
  bad "call: пустой вызов → ожидались {} и exit 0, rc=$rc, argv-хвост: $(stub_argv | tail -4)"
fi

leftovers=$(leftover_count)
check_rc 0 "$leftovers" "call: после штатных выходов остатков uwu-mcp-call.* в TMPDIR нет"

# Гигиена на неуспешных ветках: клиентский отказ (3/5) — конфиг с токеном не остаётся.
STUB_RC=3 run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list '{}' >/dev/null 2>&1
rc=$?
leftovers=$(leftover_count)
if [ "$rc" -eq 3 ] && [ "$leftovers" -eq 0 ]; then
  ok "call: клиентский отказ 3 — код насквозь, leftover 0"
else
  bad "call: ветка 3 → rc=$rc (ожидался 3), leftover=$leftovers (ожидался 0)"
fi

fresh_log
STUB_RC=5 STUB_STDERR='{"error":{"code":"tool_not_found"}}' \
  run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- no_such_tool '{}' >/dev/null 2>"$SANDBOX/stderr.log"
rc=$?
leftovers=$(leftover_count)
if [ "$rc" -eq 5 ] && [ "$(tail -1 "$SANDBOX/stderr.log")" = '{"error":{"code":"tool_not_found"}}' ] \
  && [ "$leftovers" -eq 0 ]; then
  ok "call: клиентский отказ 5 — различитель последней строкой stderr, leftover 0"
else
  bad "call: ветка 5 → rc=$rc (ожидался 5), leftover=$leftovers (ожидался 0), stderr: $(tail -1 "$SANDBOX/stderr.log" 2>/dev/null)"
fi

# Сигнальный путь: TERM в середине вызова — трап дочищает конфиг после ребёнка (exit 143).
fresh_log
env -i PATH="$SANDBOX/shim:$PATH" HOME="$SANDBOX" TMPDIR="$SANDBOX/tmp" \
  STUB_LOG="$SANDBOX/stub.log" STUB_SLEEP=2 \
  UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  bash "$SCRIPT_UNDER_TEST" task_list '{}' >/dev/null 2>&1 &
script_pid=$!
sleep 0.5
kill -TERM "$script_pid" 2>/dev/null
wait "$script_pid"; rc=$?
leftovers=$(leftover_count)
if [ "$rc" -eq 143 ] && [ "$leftovers" -eq 0 ]; then
  ok "call: TERM в середине вызова → exit 143, конфиг дочищен (leftover 0)"
else
  bad "call: TERM → ожидались 143 и leftover 0, получен rc=$rc, leftover=$leftovers"
fi

# ---- 5. help --------------------------------------------------------------

help_out=$(run_script --); rc=$?
if [ "$rc" -eq 0 ] && grep -q 'tool_not_found' <<<"$help_out" && grep -q 'Exit codes' <<<"$help_out" \
  && grep -q 'file path or an inline JSON' <<<"$help_out"; then
  ok "help: пустой вызов → exit 0, ключевые слова контракта на месте"
else
  bad "help: пустой вызов → ожидались 0 и текст контракта, получен $rc"
fi
for form in "-h" "--help"; do
  run_script -- "$form" >/dev/null 2>&1
  check_rc 0 $? "help: $form → exit 0"
done

# ---- 6. живой прогон (только UWUWU_E2E=1) ---------------------------------

if [ "${UWUWU_E2E:-0}" = "1" ]; then
  bash "$SCRIPT_UNDER_TEST" check >/dev/null 2>&1
  check_rc 0 $? "e2e: живой check → 0"
  bash "$SCRIPT_UNDER_TEST" task_get '{"number": 1852, "project": "uwuwu"}' >/dev/null 2>&1
  check_rc 0 $? "e2e: живой task_get → 0"
else
  echo "skip: живой прогон под UWUWU_E2E=1 (конвенция репо)"
fi

# ---- итог -----------------------------------------------------------------

echo "----"
echo "итог: $PASS ok, $FAIL FAIL"
[ "$FAIL" -eq 0 ]

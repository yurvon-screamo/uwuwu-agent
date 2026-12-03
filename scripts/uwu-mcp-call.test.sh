#!/usr/bin/env bash
# uwu-mcp-call.test.sh — тест-сьют контракта scripts/uwu-mcp-call.sh (uwuwu#1852).
#
# Что пинит (поведение, не строки реализации):
#   1. check-режим: match → 0; mismatch/пустой env → 1 (stale-снимок); битый токен-конф → 2.
#   2. Валидация входа call-режима ДО сети: аргументы не JSON-объект ('{bad', '[1,2]', 'null',
#      '"str"'), файл аргументов не найден, битые конфиги — громкий exit 2, клиента (bunx) не зовёт.
#   3. JSONC-ридер URL-конфига: комментарии и хвостовые запятые снимаются, содержимое строк
#      ("x // y", "//" в URL) переживает нетронутым, строгий JSON проходит, битый JSONC — 2.
#   4. Полный call-флоу офлайн (внешний клиент — заглушка bunx на PATH): маппинг имени
#      (uwuwu_task_* → task_*), токен в --config файле (Bearer) и НЕ в argv, инлайн-аргументы
#      и пустой вызов ({}) доходят до клиента, остатков uwu-mcp-call.* в TMPDIR нет,
#      коды клиента проходят насквозь (3/5, различитель — последняя строка stderr).
#   5. Живой прогон против реального сервера — только под UWUWU_E2E=1 (конвенция репо):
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
# завершается кодом из $STUB_RC (по умолчанию 0), stderr из $STUB_STDERR.
cat > "$SANDBOX/shim/bunx" <<'STUB'
#!/usr/bin/env bash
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
    "${envs[@]+"${envs[@]}"}" \
    bash "$SCRIPT_UNDER_TEST" ${args[@]+"${args[@]}"}
}

# Секции лога заглушки: argv (до STUB config file) и содержимое --config файла.
stub_argv()      { sed -n '1,/^STUB config file:$/p' "$SANDBOX/stub.log" | head -n -1; }
stub_config()    { sed -n '/^STUB config file:$/,/^STUB end config:$/p' "$SANDBOX/stub.log" | grep -v '^STUB '; }

# Фикстуры носителей: валидные по умолчанию, тесты перезаписывают под кейс.
TOK_CONF="$SANDBOX/env.d/uwuwu-mcp.conf"
URL_CONF="$SANDBOX/opencode.json"
printf 'UWUWU_MCP_TOKEN=fixture-token-cafe1234\n' > "$TOK_CONF"
printf '{"mcp":{"servers":{"uwuwu":{"url":"https://mcp.example.invalid/mcp"}}}}' > "$URL_CONF"

write_url_conf() { printf '%s' "$1" > "$URL_CONF"; }
fresh_log()      { rm -f "$SANDBOX/stub.log"; }

# ---- 1. check-режим -------------------------------------------------------

out=$(run_script UWUWU_MCP_TOKEN=fixture-token-cafe1234 UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 0 ] && grep -q "match" <<<"$out"; then
  ok "check: env == conf → exit 0"
else
  bad "check: env == conf → ожидался 0 с 'match', получен $rc: $out"
fi

out=$(run_script UWUWU_MCP_TOKEN=stale-token-deadbeef000 UWUWU_MCP_TOKEN_CONF="$TOK_CONF" \
  UWUWU_OPENCODE_CONFIG="$URL_CONF" -- check); rc=$?
if [ "$rc" -eq 1 ] && grep -q "MISMATCH" <<<"$out"; then
  ok "check: stale env → exit 1 с MISMATCH"
else
  bad "check: stale env → ожидался 1 с MISMATCH, получен $rc: $out"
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

write_url_conf '{"mcp":{"servers":{"uwuwu":{"url":"https://mcp.example.invalid/mcp"}}}}'

fresh_log
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- uwuwu_task_list '{"project":"uwuwu"}' >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ] && grep -qx 'task_list' <(stub_argv) && ! grep -q 'uwuwu_task_list' <(stub_argv); then
  ok "call: префикс uwuwu_ снимается — клиенту уходит task_list, exit 0"
else
  bad "call: маппинг имени (ожидался task_list без префикса, exit 0, rc=$rc): $(stub_argv | head -3)"
fi

if grep -q 'Bearer fixture-token-cafe1234' <(stub_config) \
  && ! grep -q 'fixture-token-cafe1234' <(stub_argv); then
  ok "call: токен в --config файле (Bearer) и отсутствует в argv"
else
  bad "call: токен не в конфиге заглушки или протёк в argv"
fi

if [ "$(grep -A1 -x -- '--tool-args-json' <(stub_argv) | tail -1)" = '{"project":"uwuwu"}' ]; then
  ok "call: инлайн-аргументы доходят до клиента"
else
  bad "call: инлайн-аргументы не дошли до заглушки: $(stub_argv | tail -4)"
fi

fresh_log
run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ] && [ "$(grep -A1 -x -- '--tool-args-json' <(stub_argv) | tail -1)" = '{}' ]; then
  ok "call: без аргументов клиент получает {} (stdin не tty)"
else
  bad "call: пустой вызов → ожидались {} и exit 0, rc=$rc, argv-хвост: $(stub_argv | tail -4)"
fi

leftovers=()
for f in "$SANDBOX/tmp"/uwu-mcp-call.*; do [ -e "$f" ] && leftovers+=("$f"); done
check_rc 0 ${#leftovers[@]} "call: остатков uwu-mcp-call.* в TMPDIR нет (найдено: ${#leftovers[@]})"

STUB_RC=3 run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- task_list '{}' >/dev/null 2>&1
check_rc 3 $? "call: код клиента 3 проходит насквозь"

fresh_log
STUB_RC=5 STUB_STDERR='{"error":{"code":"tool_not_found"}}' \
  run_script UWUWU_MCP_TOKEN_CONF="$TOK_CONF" UWUWU_OPENCODE_CONFIG="$URL_CONF" \
  -- no_such_tool '{}' >/dev/null 2>"$SANDBOX/stderr.log"
rc=$?
if [ "$rc" -eq 5 ] && [ "$(tail -1 "$SANDBOX/stderr.log")" = '{"error":{"code":"tool_not_found"}}' ]; then
  ok "call: код клиента 5, различитель — последняя строка stderr"
else
  bad "call: passthrough 5/различитель сломан (rc=$rc, stderr: $(tail -1 "$SANDBOX/stderr.log" 2>/dev/null))"
fi

# ---- 5. help --------------------------------------------------------------

run_script -- >/dev/null 2>&1
check_rc 0 $? "help: пустой вызов → exit 0"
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

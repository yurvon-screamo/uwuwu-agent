#!/usr/bin/env bash
# wait-live-wasm.test.sh — стендовые проверки server/ui/wait-live-wasm.sh (uwuwu#2418).
#
# Что пинит (UC-1/NFT-1 из постановки #2418):
# - хэш-режим с запаздывающим продом: совпадение на N-й попытке — exit 0 и хэш напечатан;
# - исчерпание бюджета — exit 1, в stderr счётчик попыток и последний хэш;
# - маркер-режим: кириллический маркер находится по байтам без strings;
# - загрузка недостижима — exit 1 с пометкой «не получен»;
# - ошибки вызова (нет файла, оба режима, пустые значения флагов, attempts=0) — exit 2
#   до поллинга (регресс раунда ревью #2418: --marker '' молча уходил в хэш-режим).
#
# Стенд — локальный HTTP на python3 (системный интерпретатор раннера, новых
# зависимостей нет): отдаваемые байты переключаются счётчиком запросов.
# Сети наружу не требует. Запуск: bash server/ui/wait-live-wasm.test.sh
# Выход: 0 — все проверки зелёные; 1 — есть провал.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$ROOT/wait-live-wasm.sh"
TMP="$(mktemp -d)"
SRV_PID=""

cleanup() {
  [ -n "$SRV_PID" ] && kill "$SRV_PID" 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT

fail=0
pass=0
check() { # check <name> <expected-exit> <actual-exit> [output-substring]
  local name="$1" want="$2" got="$3" needle="${4:-}"
  if [ "$got" -ne "$want" ]; then
    echo "FAIL: $name — exit $got, ожидался $want"; fail=$((fail + 1)); return
  fi
  if [ -n "$needle" ] && ! grep -qF -- "$needle" "$TMP/out.txt"; then
    echo "FAIL: $name — в выводе нет «$needle»"; fail=$((fail + 1)); return
  fi
  echo "PASS: $name"; pass=$((pass + 1))
}

printf 'NEW-WASM-BYTES-2418' > "$TMP/local_new.wasm"
printf 'OLD-WASM-BYTES' > "$TMP/old.wasm"

cat > "$TMP/stand.py" <<'PYEOF'
import http.server, sys
mode_file, count_file, port_file = sys.argv[1], sys.argv[2], sys.argv[3]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        try: n = int(open(count_file).read())
        except Exception: n = 0
        n += 1
        open(count_file, "w").write(str(n))
        mode = open(mode_file).read().strip()
        if mode == "hash" and n >= 3: data = b"NEW-WASM-BYTES-2418"
        elif mode == "marker" and n >= 2: data = "свежая сборка МАРКЕР2418 внутри".encode()
        elif mode == "marker": data = b"old-bytes"
        elif mode == "hash": data = b"OLD-WASM-BYTES"
        else: data = b"static-bytes"
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(port_file, "w").write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF

echo static > "$TMP/mode.txt"
echo 0 > "$TMP/count.txt"
python3 "$TMP/stand.py" "$TMP/mode.txt" "$TMP/count.txt" "$TMP/port.txt" &
SRV_PID=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$TMP/port.txt" ] && break; sleep 1; done
BASE="http://127.0.0.1:$(cat "$TMP/port.txt")"

reset_stand() { echo "$1" > "$TMP/mode.txt"; echo 0 > "$TMP/count.txt"; }

# Синтаксис и (если есть) shellcheck — дешёвый гейт того же класса, что в отчёте #2418.
bash -n "$SCRIPT"; check "bash -n" 0 $?
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck "$SCRIPT" > "$TMP/out.txt" 2>&1; check "shellcheck" 0 $?
fi

reset_stand hash
"$SCRIPT" --base "$BASE" --file "$TMP/local_new.wasm" --attempts 5 --interval 1 > "$TMP/out.txt" 2>&1
check "хэш догнал на 3-й попытке" 0 $? "OK [3/5]"

reset_stand hash
"$SCRIPT" --base "$BASE" --file "$TMP/local_new.wasm" --attempts 2 --interval 1 > "$TMP/out.txt" 2>&1
check "бюджет без обновления — exit 1 с последним хэшем" 1 $? "бюджет исчерпан: выполнено попыток 2"

reset_stand marker
"$SCRIPT" --base "$BASE" --marker 'МАРКЕР2418' --attempts 5 --interval 1 > "$TMP/out.txt" 2>&1
check "кириллический маркер на 2-й попытке" 0 $? "OK [2/5] маркер найден"

reset_stand static
"$SCRIPT" --base "$BASE" --marker 'МАРКЕР2418' --attempts 2 --interval 1 > "$TMP/out.txt" 2>&1
check "ложный маркер — exit 1" 1 $? "маркер не найден"

reset_stand static
"$SCRIPT" --base "$BASE" "$TMP/local_new.wasm" --attempts 1 --interval 1 > "$TMP/out.txt" 2>&1
check "позиционный путь (хэш не совпал) — exit 1" 1 $? "хэш не совпал"

"$SCRIPT" --base http://127.0.0.1:1 --marker x --attempts 2 --interval 1 > "$TMP/out.txt" 2>&1
check "недостижимый прод — exit 1, хэш не получен" 1 $? "не получен"

"$SCRIPT" --base "$BASE" --file "$TMP/no-such.wasm" --attempts 1 --interval 1 > "$TMP/out.txt" 2>&1
check "нет локального файла — exit 2" 2 $? "локальный wasm не найден"

"$SCRIPT" --file "$TMP/local_new.wasm" --marker x --attempts 1 --interval 1 > "$TMP/out.txt" 2>&1
check "оба режима сразу — exit 2" 2 $? "взаимоисключающи"

"$SCRIPT" --marker= --attempts 1 --interval 1 > "$TMP/out.txt" 2>&1
check "пустой --marker= — exit 2 (пин ревью-раунда)" 2 $? "--marker не может быть пустым"

"$SCRIPT" --base= --marker x --attempts 1 --interval 1 > "$TMP/out.txt" 2>&1
check "пустой --base= — exit 2" 2 $? "--base не может быть пустым"

"$SCRIPT" --attempts 0 --interval 1 --marker x > "$TMP/out.txt" 2>&1
check "attempts=0 — exit 2" 2 $? "больше 0"

echo "---"
echo "PASS=$pass FAIL=$fail"
[ "$fail" -eq 0 ]

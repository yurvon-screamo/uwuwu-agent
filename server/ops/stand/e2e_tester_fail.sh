#!/usr/bin/env bash
# e2e_tester_fail.sh — живой гейт #2687: вердикт тестера fail будит
# dev-сессию wakeup'ом сквозь границу пар каналов (B2), до мягкого пинга.
#
# Геометрия инстанса foilcap#2583: строка In Progress (дев спавнится и
# дорабатывает) → Result review (ревью approve мока) → Testing (тестер:
# сценарий test:fail мока — коммент «Статус: fail» в канале test, затем
# статус In Progress) → тот же dev-сессионный слот обязан получить
# wakeup с телом вердикта, помеченным «[channel test]».
#
# На master фаза красная тайм-боксом: канал Test срезается фильтром
# видимости wakeup-доставки, wakeup не приходит никогда, окно мягкого
# пинга (15+ мин стаи) не ожидается — после 90с прогон падает сам.
#
# Запуск: server/ops/stand/e2e_tester_fail.sh   (из каталога server; cargo build сам)
# Порты — подбор свободных (stand_ports.sh); оверрайды PORT_MOCK/PORT_SRV.
set -euo pipefail

# STAND_DIR до cd: source ниже по относительному dirname $0 после cd
# указывал в server/server/... и падал (#2434)
STAND_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$STAND_DIR/../.."   # server/
# shellcheck disable=SC1091
source "$STAND_DIR/stand_config.sh"
# stand_ports.sh подключается по пути рантайма ($(dirname "$0")) — статически
# не следует; сам файл валиден отдельно (SC1091 off на этой строке, #1304)
# shellcheck disable=SC1091
source "$STAND_DIR/stand_ports.sh"

ports="$(stand_pick_ports 2)"
read -r PORT_SRV_D PORT_MOCK_D <<<"$ports"
PORT_MOCK="${PORT_MOCK:-$PORT_MOCK_D}"; PORT_SRV="${PORT_SRV:-$PORT_SRV_D}"
# адрес мока — memory-источник маршрутов сервера (env), не конфиг (#2475)
export UWUWU_EXECUTOR_URL="http://127.0.0.1:$PORT_MOCK"
export GH_TOKEN="${GH_TOKEN:-stand-e2e-dummy}"
RUN_DIR="${UWUWU_STAND_RUN_DIR:-$(mktemp -d /tmp/uwuwu-stand-tester-fail-XXXXXX)}"
mkdir -p "$RUN_DIR"
TOKEN_FILE="$RUN_DIR/mcp-token"
LOG_MOCK="$RUN_DIR/mock.log"
LOG_SRV="$RUN_DIR/server.log"
STATE="$RUN_DIR/state.json"
CONFIG="$RUN_DIR/config.memory.toml"
sed "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|" \
  ops/config.memory.toml > "$CONFIG"
stand_append_oauth_section "$CONFIG" "$PORT_SRV"
MOCK_PID=""; SRV_PID=""
SEED_N=2066

say()  { printf '\033[1;34m[e2e-tester-fail]\033[0m %s\n' "$*"; }
fail() { printf '\033[1;31m[e2e-tester-fail FAIL]\033[0m %s\n' "$*"; KEEP=1; exit 1; }

cleanup() {
  for pid in "$SRV_PID" "$MOCK_PID"; do
    [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
  done
  [ -n "${BIN_SRV:-}" ] && rm -f "$BIN_SRV" "$BIN_MOCK"
  [ "${KEEP:-0}" = "1" ] || rm -rf "$RUN_DIR"
}
trap cleanup EXIT

mcp() {
  curl -s --max-time 10 -X POST "http://127.0.0.1:$PORT_SRV/mcp" \
    -H "Authorization: Bearer $(cat "$TOKEN_FILE" 2>/dev/null)" -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}
task_status() {
  mcp task_get "{\"number\":${1:-$SEED_N}}" | python3 -c "
import json,sys
t = json.load(sys.stdin)['result']['content'][0]['text']
print(t.split(chr(10))[0].split('— ')[-1])" 2>/dev/null
}

say "порты: сервер $PORT_SRV, мок $PORT_MOCK"
say "сборка…"
cargo build -q --bin uwuwu-server --bin mock_opencode
BIN_SRV="$RUN_DIR/uwuwu-server"
BIN_MOCK="$RUN_DIR/mock_opencode"
cp target/debug/uwuwu-server "$BIN_SRV"
cp target/debug/mock_opencode "$BIN_MOCK"
rm -f "$STATE"

UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE" \
  || fail "сервер не поднялся (health)"
# Мок стартует ПОСЛЕ выдачи токена: иначе первый акт агента уходит в
# 401 до файла токена (гонка первого тика, найдена прогоном 17.12).
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  MOCK_VERDICTS="test:fail" \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
say "стек поднят: строка $SEED_N в In Progress, очередь мока test:fail"

# 1) тестер доходит до акта fail: лог мока + коммент в канале test на доске.
SEEN=0
while [ $SEEN -lt 24 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep '"event":"mock.agent_work"' "$LOG_MOCK" 2>/dev/null | grep -q '"agent":"tester"' && break
done
grep '"event":"mock.agent_work"' "$LOG_MOCK" 2>/dev/null | grep -q '"agent":"tester"' \
  || fail "тестер не дошёл до акта за 120с (цикл Dev → ResultReview → Testing не замкнулся)"
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  mcp task_get "{\"number\":$SEED_N,\"comments_channel\":\"test\"}" | grep -q "Статус: fail" && break
  sleep 5
done
mcp task_get "{\"number\":$SEED_N,\"comments_channel\":\"test\"}" | grep -q "Статус: fail" \
  || fail "вердикт тестера не опубликован в канале test (сценарий test:fail не отработал)"
say "вердикт fail в канале test опубликован; статус строки: $(task_status $SEED_N 2>/dev/null || true)"

DEV_SESS=$(grep -o '"event":"spawn.done","number":2066,"slot":"Dev"[^}]*' "$LOG_SRV" 2>/dev/null | head -1 | grep -o '"session":"[^"]*"' | head -1 | sed 's/"session":"//;s/"//' || true)
[ -n "$DEV_SESS" ] || fail "dev-сессия строки не заспавнена (spawn.done Dev нет)"

# 2) гейт: wakeup-промпт dev-сессии с телом вердикта и меткой канала —
# тайм-бокс 90с; на master wakeup не приходит никогда (красный прогон),
# окно сталл-пинга не ждётся.
SEEN=0
while [ $SEEN -lt 18 ]; do
  SEEN=$((SEEN + 1))
  grep '"event":"mock.prompt"' "$LOG_MOCK" 2>/dev/null | grep -q "\"id\":\"$DEV_SESS\"" \
    && grep '"event":"mock.prompt"' "$LOG_MOCK" 2>/dev/null | grep "\"id\":\"$DEV_SESS\"" \
       | grep -q "Статус: fail" && break
  sleep 5
done
grep '"event":"mock.prompt"' "$LOG_MOCK" 2>/dev/null | grep "\"id\":\"$DEV_SESS\"" \
  | grep -q "Статус: fail" \
  || fail "wakeup с вердиктом тестера не доставлен dev-сессии $DEV_SESS за 90с (#2687: канал Test срезан на master)"
grep '"event":"mock.prompt"' "$LOG_MOCK" 2>/dev/null | grep "\"id\":\"$DEV_SESS\"" \
  | grep -q "\[channel test\]" \
  || fail "wakeup-промпт дева без метки канала test"
grep -q '"event":"wakeup.delivered","number":2066' "$LOG_SRV" \
  || fail "события wakeup.delivered по строке нет в логе сервера"
grep -q '"event":"stall.soft_pinged","number":2066' "$LOG_SRV" \
  && fail "мягкий пинг ушёл раньше/вместо wakeup вердикта (#2687)"
say "wakeup вердикта доставлен dev-сессии $DEV_SESS до любого мягкого пинга"

# 3) дев отработал wakeup: строка ушла с In Progress (мок ведёт в Result review).
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  ST=$(task_status $SEED_N 2>/dev/null || true)
  [ -n "$ST" ] && [ "$ST" != "In Progress" ] && break
  sleep 5
done
[ -n "${ST:-}" ] && [ "$ST" != "In Progress" ] \
  || fail "строка застыла в In Progress после wakeup — дев ход не отработал"
say "строка после wakeup: $ST"

kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
say "ИТОГ: E2E tester-fail зелёный (вердикт канала test будит dev-сессию wakeup'ом с меткой канала, мягкого пинга до доставки нет); логи: $RUN_DIR"

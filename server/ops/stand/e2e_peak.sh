#!/usr/bin/env bash
# e2e_peak.sh — живой прогон сценария владельца (18.11, #1310):
# «пик-окно × ребут ноды × приоритеты» на мок-стенде (без GitHub/LLM).
#
# Фазы (чек-лист V1–V4 юнит-матрицы tick_tests/, живьём):
#   фаза 1 (пик): medium-кандидат отложен (spawn.deferred_peak), high
#     спавнится сквозь пик, busy-сессия medium без ячейки не прерывается
#     (гард second source #1163 держит, abort-рута для неё молчит);
#     живая GLM-сессия строки с ячейкой гасится (#2206, peak.abort_busy);
#   фаза 2 (ребут ноды): исполнитель убит — тик живёт, спавны держатся
#     (spawn.held_blind_scan #1263); мок возвращается — high-строка
#     с мёртвой ячейкой респавнится (пик high не держит), medium
#     по-прежнему deferred;
#   фаза 3 (конец окна): рестарт uwuwu-server с peak off и ТЕМ ЖЕ
#     state.json — deferred-носителя нет (fact #1310: гейт пересчитывается
#     временем тика), medium выезжает на первом тике, потерь и эскалаций нет;
#   фаза 4 (#2113): дример в пике не спавнит носителя, после рестарта с
#     peak off — спавнит. Wakeup пинится юнитом (в стенде нет живого линка).
# Сценарий держит явную GLM-карту через UWUWU_MEMORY_MODELS_JSON (#2475):
#   прод-карта spawn_settings уводит developer на opencode-go, которого
#   peak не откладывает.
#
# Запуск: server/ops/stand/e2e_peak.sh   (из каталога server; cargo build сам)
# Порты — подбор свободных (stand_ports.sh), оверрайды PORT_MOCK/PORT_SRV
# работают как раньше: PORT_MOCK=X PORT_SRV=Y bash e2e_peak.sh
# Пик реален (weekday-гейт PeakWindow): прогон в будни; в выходные —
# громкий отказ с причиной, не тихий скип.
set -euo pipefail

# STAND_DIR до cd: source ниже по относительному dirname $0 после cd указывал в server/server/... и падал (#2434)
STAND_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$STAND_DIR/../.."   # server/
# Срез секций рантайма — общий хелпер stand_config.sh (#1822): allow-list
# обязательных секций validate_runtime; секции активации ([quota] и
# следующие) в конфиг стенда не едут — стенды «без GitHub/LLM».
# shellcheck disable=SC1091
source "$STAND_DIR/stand_config.sh"
# Порты: оверрайды заданы — как есть; не заданы — свободные из пробы-бинда:
# и с e2e.sh, и между параллельными прогонами самого peak столкновений нет
# (#1304). stand_ports.sh — первая python3-зависимость этого скрипта
# stand_ports.sh подключается по пути рантайма ($(dirname "$0")) — статически
# не следует; сам файл валиден отдельно (SC1091 off на этой строке, #1304)
# shellcheck disable=SC1091
source "$STAND_DIR/stand_ports.sh"

ports="$(stand_pick_ports 2)"
read -r PORT_SRV_D PORT_MOCK_D <<<"$ports"
PORT_MOCK="${PORT_MOCK:-$PORT_MOCK_D}"; PORT_SRV="${PORT_SRV:-$PORT_SRV_D}"
TOKEN_FILE="/tmp/uwuwu-stand-token-$PORT_SRV"  # OAuth-токен стенда (#2318): свежий после каждого старта сервера
# config.secrets() валидирует GH_TOKEN безусловно (non_empty_env), хотя
# memory-driver в GitHub не ходит — дамми достаточно (основной e2e.sh
# молча полагается на GH_TOKEN окружения хоста; тут — явная ручка)
export GH_TOKEN="${GH_TOKEN:-stand-e2e-dummy}"
RUN_DIR="${UWUWU_STAND_RUN_DIR:-$(mktemp -d /tmp/uwuwu-stand-peak-XXXXXX)}"
mkdir -p "$RUN_DIR"
LOG_MOCK="$RUN_DIR/mock.log"
LOG_SRV="$RUN_DIR/server.log"
STATE="$RUN_DIR/state.json"
SEED_BUSY=2060   # medium In Progress: ход «в полёте» (сессия в env, #1163)
SEED_M=2061      # medium Design: спавн-кандидат — deferred_peak
SEED_H=2062      # high Design: спавн сквозь пик
SEED_P=2063      # medium In Progress с ячейкой: живой GLM-ход гасится в пике
CONFIG="$RUN_DIR/config.peak.toml"
PEAK_PROVIDER_STAND="zai-coding-plan"
FLASH_MODEL_STAND="$PEAK_PROVIDER_STAND/glm-peak-stand#high"
# #2475: адрес мока и карты моделей — env memory-источника, не конфиг.
# developer — на flash целевого провайдера (пик-сценарий #1310/#1824:
# прод-карта держит developer на flash/opencode-go — пик его не держит).
export UWUWU_EXECUTOR_URL="http://127.0.0.1:$PORT_MOCK"
export UWUWU_MEMORY_MODELS_JSON="{\"aliases\":{\"flash\":\"$FLASH_MODEL_STAND\",\"common\":\"opencode-go/hy4-flash-free\",\"smart\":\"zai-coding-plan/glm-5.4\"},\"assignments\":{\"default\":\"common\",\"developer\":\"flash\",\"plan-reviewer\":\"smart\",\"code-quality-reviewer\":\"smart\",\"tester\":\"flash\",\"test-reviewer\":\"smart\",\"analyst\":\"common\",\"analyst-reviewer\":\"common\",\"dreamer\":\"smart\"}}"
CONFIG_OFF="$RUN_DIR/config.nopeak.toml"
MOCK_PID=""; SRV_PID=""

say()  { printf '\033[1;34m[e2e-peak]\033[0m %s\n' "$*"; }
fail() { printf '\033[1;31m[e2e-peak FAIL]\033[0m %s\n' "$*"; KEEP=1; exit 1; }
mcp()  { # MCP-вызов на локальный сервер (нужен только для claims ячейки #2206)
  curl -s --max-time 10 -X POST "http://127.0.0.1:$PORT_SRV/mcp" \
    -H "Authorization: Bearer $(cat "$TOKEN_FILE" 2>/dev/null)" -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}

say "порты: сервер $PORT_SRV, мок $PORT_MOCK"

cleanup() {
  for pid in "$SRV_PID" "$MOCK_PID"; do
    [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
  done
  [ -n "${BIN_SRV:-}" ] && rm -f "$BIN_SRV" "$BIN_MOCK"
  [ "${KEEP:-0}" = "1" ] || rm -rf "$RUN_DIR"
}
trap cleanup EXIT
# Ассерты — по логам сервера/мока (grep событий): MCP-вызовы здесь не нужны
# (в отличие от e2e.sh, где mcp() — основной инструмент).

# Пик реален: PeakWindow держит только будни (weekday 1..=5). Выходной —
# громкий отказ с причиной (детерминизм прогона важнее автоскипа).
WD="$(date -u +%u)"
[ "$WD" -le 5 ] || fail "сегодня выходной (weekday=$WD): PeakWindow по канону не держит — прогон перенести на будни"

# Окно вокруг текущего времени UTC: держит фазы 1–2 (~3 мин), фаза 3 —
# рестарт сервера с peak off («конец окна» без ожидания).
START=$(( $(date -u +%-H) * 60 + 10#$(date -u +%-M) - 1 ))
END=$(( START + 40 ))
say "окно пика: будни, [${START}, ${END}) минут UTC (сейчас ~$((START+1)))"

cat > "$CONFIG" <<EOF
mode = "live"
poll_sec = 10
port = $PORT_SRV

[policy]
cup = 7
peak = { enabled = true, start_min = $START, end_min = $END }

[[project]]
name = "uwuwu"
repo = "yurvon-screamo/uwuwu-agent"
checkout = "/home/operator/uwuwu-agent"
env_root = "/home/operator/agents-env"
EOF
stand_append_runtime_sections "$CONFIG"
stand_append_oauth_section "$CONFIG" "$PORT_SRV"
# uwuwu#1798: развязка от живых карт моделей и провайдера пика. Секции
# дописаны полностью (частичная [pipeline] сервер не принял бы: у PipelineCfg
# нет serde-дефолтов) — подменяем только значения, от которых зависит фаза 1.
# medium-кандидат (developer → flash) обязан быть целевого провайдера,
# иначе peak_applies его не держит и стенд зелёный по чужой причине.
sed -i "s/^peak_provider = .*/peak_provider = \"$PEAK_PROVIDER_STAND\"/" "$CONFIG"
# flash/developer больше не в конфиге: env UWUWU_MEMORY_MODELS_JSON выше.
# Конец окна: peak off (V3/V4 — гейт оценивается временем тика после рестарта)
sed 's/peak = { enabled = true.*}/peak = { enabled = false, start_min = 0, end_min = 0 }/' \
  "$CONFIG" > "$CONFIG_OFF"

say "сборка…"
cargo build -q --bin uwuwu-server --bin mock_opencode
BIN_SRV="$RUN_DIR/uwuwu-server"
BIN_MOCK="$RUN_DIR/mock_opencode"
cp target/debug/uwuwu-server "$BIN_SRV"
cp target/debug/mock_opencode "$BIN_MOCK"
rm -f "$STATE"

start_mock() { # busy: сессии с ходом в полёте (busy по union-скану, #1231)
  MOCK_MODE=busy MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
    "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
  MOCK_PID=$!
  sleep 1
}

say "фаза 1: пик держит medium-кандидат, high идут сквозь пик"
start_mock
# ход «в полёте»: живая сессия в env строки 2060 (second source #1163) —
# busy по union-скану; строка без ячейки — спавн держится гардом, не гейтом
ENV_DIR="/home/operator/agents-env/$SEED_BUSY"
BUSY_SID=$(curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session" \
  -H 'Content-Type: application/json' \
  -d "{\"title\":\"turn-2060\",\"location\":{\"directory\":\"$ENV_DIR\"}}" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["id"])')
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="Задачи uwuwu:$SEED_BUSY:In Progress:Medium;Задачи uwuwu:$SEED_M:Design:Medium;Задачи uwuwu:$SEED_H:Design:High;Задачи uwuwu:$SEED_P:In Progress:Medium" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 2
# Ячейка Dev строки 2063 — живая busy-сессия; пик обязан прервать её ход.
PEAK_SID=$(curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session" \
  -H 'Content-Type: application/json' \
  -d "{\"title\":\"turn-2063\",\"location\":{\"directory\":\"/home/operator/agents-env/$SEED_P\"}}" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["id"])')
# ход в полёте: prompt в busy-режиме мока ставит busy=true (#1231)
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$PEAK_SID/prompt" \
  -H 'Content-Type: application/json' -d '{"text":"turn in flight"}' >/dev/null
mcp task_claim "{\"number\":$SEED_P,\"session\":\"$PEAK_SID\"}" >/dev/null
sleep 23   # 2+ тика в пике
grep -q '"event":"spawn.deferred_peak","number":'$SEED_M "$LOG_SRV" \
  || fail "medium-кандидат $SEED_M не отложен пиком (spawn.deferred_peak нет)"
grep -q '"event":"spawn.done","number":'$SEED_H "$LOG_SRV" \
  || fail "high $SEED_H не прошёл сквозь пик"
M_SPAWN=$(grep -oE '"event":"spawn.done","number":'$SEED_M "$LOG_SRV" | wc -l || true)
[ "$M_SPAWN" -eq 0 ] || fail "medium $SEED_M заспавнен В ПИКЕ: $M_SPAWN"
grep -q '"event":"spawn.held_live_session"' "$LOG_SRV" \
  || fail "ход 2060 не держится гардом second source (#1163)"
if grep 'mock.session_aborted' "$LOG_MOCK" | grep -q "\"id\":\"$BUSY_SID\""; then
  fail "ход $SEED_BUSY без ячейки не должен прерываться (second source #1163)"
fi
grep -q "\"event\":\"peak.abort_busy\",\"number\":$SEED_P" "$LOG_SRV" \
  || fail "живой GLM-ход $SEED_P не погашен пиком (peak.abort_busy нет)"
grep 'mock.session_aborted' "$LOG_MOCK" | grep -q "\"id\":\"$PEAK_SID\"" \
  || fail "abort-рута для $SEED_P не дёрнулась"
say "фаза 1 ок: 2061 deferred, 2062 спавнен, ход 2060 жив (held_live), ход 2063 погашен пиком"

say "фаза 2: ребут ноды — исполнитель умирает вместе с сессиями"
kill "$MOCK_PID" 2>/dev/null || true; wait "$MOCK_PID" 2>/dev/null || true; MOCK_PID=""
sleep 25   # 2+ тика на мёртвом исполнителе
grep -q '"event":"spawn.held_blind_scan"' "$LOG_SRV" \
  || fail "на мёртвом исполнителе нет слепого hold (#1263): спавн вслепую?"
grep -q '"event":"tick.completed"' "$LOG_SRV" \
  || fail "тик умер на ребуте ноды"
say "ребут: тик живёт, спавны держатся (blind hold)"
start_mock
sleep 25   # тик после «включения ноды»
H_SPAWNS=$(grep -oE '"event":"spawn.done","number":'$SEED_H "$LOG_SRV" | wc -l || true)
[ "$H_SPAWNS" -ge 2 ] || fail "high $SEED_H не респавнился после ребута (ячеёка с мёртвой сессией): $H_SPAWNS"
grep -q '"event":"spawn.deferred_peak","number":'$SEED_M "$LOG_SRV" \
  || fail "medium $SEED_M после ребута не держится пиком"
say "фаза 2 ок: high респавнился после ребута ($H_SPAWNS спавнов), medium всё ещё в пике"

say "фаза 3: конец окна — рестарт сервера (peak off), state переживает рестарт"
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
sleep 1
[ -f "$STATE" ] || fail "state.json не пережил рестарт (носитель потерян)"
UWUWU_SERVER_CONFIG=$CONFIG_OFF UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="Задачи uwuwu:$SEED_BUSY:In Progress:Medium;Задачи uwuwu:$SEED_M:Design:Medium;Задачи uwuwu:$SEED_H:Design:High;Задачи uwuwu:$SEED_P:In Progress:Medium" \
  RUST_LOG=info "$BIN_SRV" >>"$LOG_SRV" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # первый тик после конца окна
grep -q '"event":"spawn.done","number":'$SEED_M "$LOG_SRV" \
  || fail "medium $SEED_M не выехал после конца окна (отложенный спавн потерян?)"
say "фаза 3 ок: medium выехал на первом тике после окна (рестарт потерь не принёс)"
grep -q 'loop_escalated' "$LOG_SRV" \
  && fail "луп-гвард эскалировал — ложный сталл на deferred"
say "итог: сценарий владельца пережит живьём — без потери отложенных спавнов и без ложных сталлов"

# Фаза 4 (#2113): дример в пике не спавнит носителя, после конца окна тот же
# кандидат обрабатывается. Wakeup живой дример-сессии здесь не проверяется
# (state свежий, линка нет) — он пинится юнитом tick_tests/peak.rs.
# Свой мок в agent-режиме (ход завершается outcome+токенами) и свежий state.
say "фаза 4: дример в пике молчит, после окна — спавнится (#2113)"
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
kill "$MOCK_PID" 2>/dev/null || true; wait "$MOCK_PID" 2>/dev/null || true; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_DREAM="$RUN_DIR/server-dream-peak.log"
LOG_MOCK_DREAM="$RUN_DIR/mock-dream-peak.log"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK_DREAM" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_DREAM" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# юзер: рабочая сессия отработала (финал, токены > 0), затем уснула
WORK_RESP=$(curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session" \
  -H 'Content-Type: application/json' -d '{"title":"dream-work-2113"}')
WORK_ID=$(echo "$WORK_RESP" | python3 -c "
import json,sys
d = json.load(sys.stdin)
print((d.get('data') or d).get('id',''))")
[ -n "$WORK_ID" ] || fail "мок не создал work-сессию: [$WORK_RESP]"
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/prompt" \
  -H 'Content-Type: application/json' -d '{"text":"поработал над задачей"}' >/dev/null
sleep 1
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/age" \
  -H 'Content-Type: application/json' -d '{"ms":1900000}' >/dev/null
sleep 25   # 2+ тика в пике
grep -q '"event":"dreamer.deferred_peak"' "$LOG_SRV_DREAM" \
  || fail "пик не отложил дримера (dreamer.deferred_peak нет)"
grep -qa '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" \
  && fail "дример заспавнил носителя В ПИКЕ (#2113)"
say "пик ок: дример отложен, носителя в пике нет"

# Конец окна: рестарт сервера с peak off и тем же state.json
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
sleep 1
[ -f "$STATE" ] || fail "state.json не пережил рестарт в фазе дримера"
UWUWU_SERVER_CONFIG=$CONFIG_OFF UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  RUST_LOG=info "$BIN_SRV" >>"$LOG_SRV_DREAM" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # первый тик после конца окна
grep -q '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" \
  || fail "дрим не выехал после конца окна (кандидат потерян?)"
say "фаза 4 ок: дример молчал в пике и спавнил носителя сразу после окна"

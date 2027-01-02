#!/usr/bin/env bash
# e2e.sh — автоматический E2E мок-стенда uwuwu-server (без GitHub/LLM).
#
# Покрывает инцидент #1046 (15.11) комплексно:
#   фаза 1 (observe-яд): строка In Progress с пустым слотом живёт в observe
#     2+ тика — счётчики спавн-петель НЕ заряжаются (state.json чист);
#   фаза 2 (live-цикл с ре-энтри + семейство-непрерывность #1237):
#     полный цикл Design → … → Review, где ревью результата один раз даёт
#     request_changes (+die → respawn) — луп-гвард не эскалирует; дев-сессия
#     переезжает из Design в In Progress (семейная ячейка «Сессия dev»),
#     чужой вердикт будит продолжающуюся сессию;
#   фаза 3 (мульти-экзекьютор): маршрутизация проект → executor, отказ
#     исполнителя без паралича тика (#1203);
#   фаза 4 (гард #1163): живая сессия в env строки при пустой ячейке —
#     спавн держится вторым источником (spawn.held_live_session), после
#     удаления сироты спавн происходит;
#   фаза 5 (self-эхо #1204 в прод-геометрии #1237): медленный мок
#     (акт 16с при тике 10с — запас #2155) — собственный хвост срезается живьём,
#     единственная доставка — чужой вердикт продолжающейся сессии.
#   фаза 6 (слепой hold #1263): исполнитель недоступен — спавн держится
#     (spawn.held_blind_scan, спавнов 0), после возврата исполнителя
#     спавн происходит.
#   фаза 7 (gate-заглушка #1160), фаза 8 (преемпшен CUP #1259),
#   фаза 9 (клин холодного ящика #1293) удалена: фича вырезана из носителя (#1531), скрипт фазу не гоняет (#2434).
#   фаза 10 (дример #1306): revival отдрименной сессии → wakeup ТОЙ ЖЕ
#     дример-сессии (ADR-005 1:1), без revival — тишина; watermark+линк
#     в state.json.
#   фаза 14 (env-gc #1431, батч #1526): observe логирует кандидатов, live
#     сносит кандидатов ОДНОЙ командой по вердиктам мока; реальный
#     task-env-gc.sh на фикстурах (батч-вызов, FAIL/abort-изоляция строки).
#   фаза 16 (#1607): мастер-сессия тестера (1 спавн + re-entry wake в ту же
#     сессию, без компакта) + мастер-сессия аналитика (волна пачкой →
#     привязка в state.json → вторая волна reuse) + компакт-проход
#     (адмиссия idle-сессии + метка коулдауна).
#   фаза 17 (#1619): вопрос из Design → Needs attention; ответ владельца
#     через агента (аргумент owner_answer) возвращает строку в Design без
#     ручного флипа; без ответа и с пробелами — громкий отказ гейта.
#   фаза 18 (#1837): вердикт-канал счётчика раундов — Low-only approve
#     (status+verdict) не двигает счётчик, request_changes — инкремент,
#     stale-вердикт стирается статусной записью без вердикта.
#   фаза 19 (#1884): кап ревью-раундов 7 на живом тике — шесть request_changes
#     считаются и назначают следующий раунд, седьмой паркует строку в Needs
#     attention с дайджестом без восьмого раунда; GEMINI_API_KEY в окружении
#     не оживляет выпиленный контур. Легаси-секция [judge] в конфиг не
#     дописывается: корень Config под deny_unknown_fields (#2475) такой
#     конфиг отказывает на старте — класс пинит unit-тест
#     legacy_executor_section_refuses_start_naming_the_field
#     (config_startup_contract.rs), здесь остаётся живой тик.
#
# Запуск: server/ops/stand/e2e.sh   (из каталога server; cargo build сам)
# Выход: 0 — ок; 1 — провал с диагнозом. Логи/state/config — mktemp-рандир
# (печатается в упавших сообщениях). Параллельные прогоны изолированы по
# рандиру и портам: без оверрайдов порты подбираются свободными
# (stand_ports.sh, печатаются при старте) — гонка параллельных стендов
# снята классом (#1304). Ручной оверрайд: PORT_MOCK=X PORT_SRV=Y bash
# e2e.sh (MOCK2_PORT — второй мок фазы 3) — занятость на зовущем.
set -euo pipefail

# STAND_DIR до cd: source ниже по относительному dirname $0 после cd указывал в server/server/... и падал (#2434)
STAND_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$STAND_DIR/../.."   # server/

# Срез секций рантайма — общий хелпер stand_config.sh (#1822): allow-list
# обязательных секций validate_runtime; секции активации ([quota] и
# следующие) в конфиг стенда не едут — стенды «без GitHub/LLM». Гард
# #1837 (секция уже в цели — не дописывать) живёт в хелпере.
# shellcheck disable=SC1091
source "$STAND_DIR/stand_config.sh"
# stand_ports.sh подключается по пути рантайма ($(dirname "$0")) — статически
# не следует; сам файл валиден отдельно (SC1091 off на этой строке, #1304)
# shellcheck disable=SC1091
source "$STAND_DIR/stand_ports.sh"
# Порты: оверрайд задан — как есть; не задан — свободные из пробы-бинда
# (подбор в переменную: отказ stand_pick_ports роняет прогон здесь —
# set -e на присваивании; пустые порты дальше не едут).
ports="$(stand_pick_ports 3)"
read -r PORT_SRV_D PORT_MOCK_D MOCK2_PORT_D <<<"$ports"
PORT_MOCK="${PORT_MOCK:-$PORT_MOCK_D}"; PORT_SRV="${PORT_SRV:-$PORT_SRV_D}"
MOCK2_PORT="${MOCK2_PORT:-$MOCK2_PORT_D}"
# #2475: адрес мока — memory-источник маршрутов сервера (env), не конфиг.
export UWUWU_EXECUTOR_URL="http://127.0.0.1:$PORT_MOCK"
# config.secrets() валидирует GH_TOKEN безусловно (non_empty_env), хотя
# observe/live-стенд GitHub не зовёт (моки): без ручки скрипт молча
# полагается на GH_TOKEN окружения хоста; тут — явная ручка (паттерн
# e2e_peak.sh/e2e_cup.sh, #1822)
export GH_TOKEN="${GH_TOKEN:-stand-e2e-dummy}"
SEED_N=2046
# Рандир логов/state: /tmp по умолчанию; UWUWU_STAND_RUN_DIR — оверрайд
# (параллельные прогоны и внешние чистки /tmp — изоляция в scratch канона)
RUN_DIR="${UWUWU_STAND_RUN_DIR:-$(mktemp -d /tmp/uwuwu-stand-XXXXXX)}"
mkdir -p "$RUN_DIR"
TOKEN_FILE="$RUN_DIR/mcp-token"  # OAuth-токен стенда (#2318): свежий после каждого старта сервера
LOG_MOCK="$RUN_DIR/mock.log"
LOG_SRV_OBS="$RUN_DIR/server-observe.log"
LOG_SRV_LIVE="$RUN_DIR/server-live.log"
# Фаза 4 перезапускает сервер с другим state; свой лог, чтобы > не стёр
# фазу 2 в сохранённом при fail() рандире (#2155)
LOG_SRV_P4="$RUN_DIR/server-live-phase4.log"
LOG_SRV_ECHO="$RUN_DIR/server-echo.log"
STATE="$RUN_DIR/state.json"
# конфиг под рандир: executor url → порт фазового мока, state.json — рядом
# с конфигом (cfg.state_path: config-adjacent), shared-файлов не остаётся
CONFIG="$RUN_DIR/config.memory.toml"
sed "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|" \
  ops/config.memory.toml > "$CONFIG"
stand_append_oauth_section "$CONFIG" "$PORT_SRV"
MOCK_PID=""; SRV_PID=""; MOCK2_PID=""

say()  { printf '\033[1;34m[e2e]\033[0m %s\n' "$*"; }
fail() { printf '\033[1;31m[e2e FAIL]\033[0m %s\n' "$*"; KEEP=1; exit 1; }

say "порты: сервер $PORT_SRV, мок $PORT_MOCK, мок-2 $MOCK2_PORT"

cleanup() { # только СВОИ процессы (pid-scoped): параллельные стенды не трогаем
  for pid in "$SRV_PID" "$MOCK_PID" "$MOCK2_PID"; do
    [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
  done
  # пер-ран бинари тяжёлые (~2.2 ГБ debug-сборка) — снимаются ВСЕГДА:
  # /tmp — tmpfs, неприбранный рандир добивал бы диск каскадом на чужие
  # прогоны. Рандир с логами сохраняется ТОЛЬКО при fail()-выходе
  # (KEEP=1 — диагностика падения); смерть по set -e минуя fail() (например,
  # отказ команды вне fail-обёртки) сносит рандир целиком вместе с логами
  [ -n "${BIN_SRV:-}" ] && rm -f "$BIN_SRV" "$BIN_MOCK"
  [ "${KEEP:-0}" = "1" ] || rm -rf "$RUN_DIR"
}
trap cleanup EXIT

mcp() { # MCP-вызов на локальный сервер
  curl -s --max-time 10 -X POST "http://127.0.0.1:$PORT_SRV/mcp" \
    -H "Authorization: Bearer $(cat "$TOKEN_FILE" 2>/dev/null)" -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}
task_status() { # статус строки через task_get (по умолчанию — seed фазы)
  mcp task_get "{\"number\":${1:-$SEED_N}}" | python3 -c "
import json,sys
t = json.load(sys.stdin)['result']['content'][0]['text']
print(t.split(chr(10))[0].split('— ')[-1])" 2>/dev/null
}

say "сборка…"
cargo build -q --bin uwuwu-server --bin mock_opencode
# Бинари стенда — per-run копия в рандир: чтение target/debug безопасно при
# чужом прогоне, запись в свежий файл RUN_DIR не даёт ETXTBSY на cp — два
# прогона одного ворктри не мешают друг другу. Утечка убитого стека
# (нетрапленный KILL) держит порт — прогон умрёт громко на bind_failed
# (event http.bind_failed в логе); порты — через env, рандир свой
BIN_SRV="$RUN_DIR/uwuwu-server"
BIN_MOCK="$RUN_DIR/mock_opencode"
cp target/debug/uwuwu-server "$BIN_SRV"
cp target/debug/mock_opencode "$BIN_MOCK"
# утечка нетрапленного KILL держит порт — прогон умрёт ГРОМКО на
# bind_failed (event http.bind_failed), не поведя цикл чужим процессом
rm -f "$STATE"

say "фаза 1: observe не заряжает счётчики петель"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  MOCK_VERDICTS="result:request_changes+die" \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=observe \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_OBS" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # 2+ тика (poll 10с)
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
sleep 1
python3 - "$STATE" <<'PY'
import json, sys
st = json.load(open(sys.argv[1]))
loops = st.get("spawn_loops") or {}
assert not loops, f"observe зарядил счётчики петель: {loops}"
print(f"[e2e] state чист: spawn_loops={loops}")
PY
say "фаза 1 ок: observe без зарядки счётчиков"

say "фаза 2: live-цикл с ре-энтри (result request_changes+die → мёртвая dev-ячейка → respawn)"
rm -f "$STATE"
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:Design" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_LIVE" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# сценарий вердиктов: первое ревью результата — на доработку (с мёртвой
# dev-ячейкой), дальше approve
SEEN_OK=0
while [ $SEEN_OK -lt 60 ]; do   # до 5 минут
  SEEN_OK=$((SEEN_OK + 1))
  sleep 5
  S="$(task_status || true)"
  case "$S" in
    *Review) say "цикл замкнут: $S"; break ;;
    *attention*|*Needs*) fail "строка в $S (луп-гвард эскалировал?)" ;;
  esac
done
[ "${S:-}" = "" ] && fail "seed-строка не читается (сервер жив? лог: $LOG_SRV_LIVE)"
case "$S" in *Review) ;; *) fail "цикл не замкнут за 5 мин, статус: $S";; esac

grep -q "loop_escalated" "$LOG_SRV_LIVE" && fail "loop_escalated в live-логе"
# семейная непрерывность (#1237): Design → In Progress НЕ спавнит нового
# дева — design-сессия переезжает (семейная ячейка «Сессия dev»), чужой
# вердикт план-ревью будит продолжающуюся сессию. Единственный slot-Dev
# спавн — respawn после +die (мёртвая семейная ячейка); второй означал бы
# дубль-спавн на переходе — регресс к по-слотовому хранению.
DEV_SPAWNS=$(grep -oE '"event":"spawn.done","number":'$SEED_N',"slot":"Dev"' "$LOG_SRV_LIVE" | wc -l || true)
DESIGN_SPAWNS=$(grep -oE '"event":"spawn.done","number":'$SEED_N',"slot":"Design"' "$LOG_SRV_LIVE" | wc -l || true)
[ "$DEV_SPAWNS" -eq 1 ] || fail "семейство-непрерывность сломана (дев-спавнов: $DEV_SPAWNS, ожидается 1 — respawn после +die)"
[ "$DESIGN_SPAWNS" -eq 1 ] || fail "design-спавнов: $DESIGN_SPAWNS (ожидается 1)"
DELIVERED=$(grep -cE '"event":"(wakeup\.delivered|stage\.dev_boundary_prompt_delivered)"' "$LOG_SRV_LIVE" || true)
[ "$DELIVERED" -ge 1 ] || fail "чужой вердикт не разбудил продолжающуюся сессию (delivered: $DELIVERED)"
# #1993: на approve плана дев получает вердикт в том же вызове, что и
# компакция — событие своей ветки, не wakeup.delivered; мок пишет
# compaction-сообщение в хвост (геометрия саммари).
BOUNDARY=$(grep -c '"event":"stage.dev_boundary_prompt_delivered"' "$LOG_SRV_LIVE" || true)
[ "$BOUNDARY" -ge 1 ] || fail "доставка границы дева не зафиксирована (stage.dev_boundary_prompt_delivered: $BOUNDARY)"
COMPACTS=$(grep -c '"event":"mock.session_compacted"' "$LOG_MOCK" || true)
[ "$COMPACTS" -ge 1 ] || fail "компакция дева не дошла до исполнителя (mock.session_compacted: $COMPACTS)"
# Ровно одна компакция сессии границы: стенд также компактит респавненную
# сессию в фазе 16-geometry, поэтому считаем по id из события адмиссии.
BOUND_SESSION=$(grep -o "\"event\":\"stage.dev_boundary_compact_admitted\",\"number\":$SEED_N,\"session\":\"[^\"]*\"" \
  "$LOG_SRV_LIVE" | sed -E 's/.*"session":"([^"]*)".*/\1/' | head -1 || true)
[ -n "$BOUND_SESSION" ] || fail "фаза 2: нет сессии адмиссии границы"
BOUND_COMPACTS=$(grep -c "\"event\":\"mock.session_compacted\",\"id\":\"$BOUND_SESSION\"" "$LOG_MOCK" || true)
[ "$BOUND_COMPACTS" -eq 1 ] || fail "фаза 2: компакций сессии границы $BOUND_COMPACTS, ожидается ровно одна"
say "фаза 2 ок: ре-энтри + семейство-непрерывность (design: $DESIGN_SPAWNS, dev-respawn: $DEV_SPAWNS, wake: $DELIVERED, boundary: $BOUNDARY, compact: $COMPACTS), эскалаций нет"

say "фаза 2b: граница дева при CUP=1 — одна компакция, без лишнего спавна (#1993)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
CONFIG_BOUND="$RUN_DIR/config.boundary.toml"
cat > "$CONFIG_BOUND" <<EOF
mode = "live"
poll_sec = 10
port = $PORT_SRV

[policy]
cup = 1
peak = { enabled = false, start_min = 0, end_min = 0 }

[[project]]
name = "uwuwu"
repo = "yurvon-screamo/uwuwu-agent"
checkout = "/home/operator/uwuwu-agent"
env_root = "/home/operator/agents-env"
EOF
stand_append_runtime_sections "$CONFIG_BOUND"
stand_append_oauth_section "$CONFIG_BOUND" "$PORT_SRV"
LOG_MOCK_BOUND="$RUN_DIR/mock-boundary.log"
LOG_SRV_BOUND="$RUN_DIR/server-boundary.log"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 MOCK_VERDICTS="plan:approve" \
  "$BIN_MOCK" >"$LOG_MOCK_BOUND" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG_BOUND UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2100:Design" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_BOUND" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 40 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"stage.dev_boundary_prompt_delivered","number":2100' "$LOG_SRV_BOUND" && break
done
grep -q '"event":"stage.dev_boundary_prompt_delivered","number":2100' "$LOG_SRV_BOUND" \
  || fail "фаза 2b: доставка границы при CUP=1 не случилась (лог: $LOG_SRV_BOUND)"
COMPACTS=$(grep -c '"event":"mock.session_compacted"' "$LOG_MOCK_BOUND" || true)
[ "$COMPACTS" -eq 1 ] || fail "фаза 2b: компакций $COMPACTS, ожидается ровно одна"
DEV_SPAWNS=$(grep -c '"event":"spawn.done","number":2100,"slot":"Dev"' "$LOG_SRV_BOUND" || true)
[ "$DEV_SPAWNS" -eq 0 ] || fail "фаза 2b: лишний спавн дева ($DEV_SPAWNS)"
DESIGN_SPAWNS=$(grep -c '"event":"spawn.done","number":2100,"slot":"Design"' "$LOG_SRV_BOUND" || true)
[ "$DESIGN_SPAWNS" -eq 1 ] || fail "фаза 2b: design-спавнов $DESIGN_SPAWNS (ожидается 1)"
grep -q '"event":"stage.dev_boundary_compact_admitted","number":2100' "$LOG_SRV_BOUND" \
  || fail "фаза 2b: нет адмиссии компакции"
say "фаза 2b ок: CUP=1, компакция 1, спавнов дева 0, design 1, адмиссия зафиксирована"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"

say "фаза 3: мульти-экзекьютор — маршрутизация проект → executor + отказ исполнителя (#1203)"
# фаза 2 оставила свой стек — чистим ЯВНО по pid (чужие прогоны не трогаем)
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""; MOCK2_PID=""
sleep 1
rm -f "$STATE"
# MOCK2_PORT — самостоятельный порт второго мока (подбор/оверрайд на верху
# скрипта): сосед-деривация PORT_MOCK+1 снесена — само соседство было
# источником столкновений параллельных стендов (#1304)
LOG_MOCK2="$RUN_DIR/mock2.log"
LOG_SRV_MULTI="$RUN_DIR/server-multi.log"
CONFIG_MULTI="$RUN_DIR/config.memory-multi.toml"
# портируемый конфиг: статические порты 8099/8098 → прогонные
sed -e "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|" \
    -e "s|http://127.0.0.1:8098|http://127.0.0.1:$MOCK2_PORT|" \
    ops/config.memory-multi.toml > "$CONFIG_MULTI"
stand_append_oauth_section "$CONFIG_MULTI" "$PORT_SRV"
# мок-1 (дефолтный executor): agent-режим — ведёт uwuwu-цикл до Review
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 MOCK_VERDICTS="result:approve" \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
# мок-2 (named executor «mock2»): dead-режим — спавн «успешен» (create/
# command/prompt живут), но сессия сразу 404 на чтение: красный исполнитель
# идёт по существующей семантике dead-respawn-петли (луп-гвард → Needs
# attention), без тишины
MOCK_MODE=dead MOCK_PORT=$MOCK2_PORT MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" \
  "$BIN_MOCK" >"$LOG_MOCK2" 2>&1 &
MOCK2_PID=$!
sleep 1
# конфиг фазы 3 — в ран-дир (state.json пишется рядом с конфигом; конфиг
# в ops/ делал state общим между прогонами — луп-гварды персистили и
# эскалировали свежие строки мгновенно, #1231 конфликт-kickoff)
CONFIG_MULTI="$RUN_DIR/config-memory-multi.toml"
sed "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|; s|http://127.0.0.1:8098|http://127.0.0.1:$MOCK2_PORT|" \
  ops/config.memory-multi.toml > "$CONFIG_MULTI"
stand_append_oauth_section "$CONFIG_MULTI" "$PORT_SRV"
UWUWU_MEMORY_ROUTES_JSON="[{\"name\":\"mock1\",\"url\":\"http://127.0.0.1:$PORT_MOCK\",\"is_default\":true,\"enabled\":true,\"projects\":[\"uwuwu\"]},{\"name\":\"mock2\",\"url\":\"http://127.0.0.1:$MOCK2_PORT\",\"is_default\":false,\"enabled\":true,\"projects\":[\"game-project-mock\"]}]" \
UWUWU_SERVER_CONFIG=$CONFIG_MULTI UWUWU_HUB_DRIVER=memory UWUWU_SERVER_MODE=live PORT=$PORT_SRV \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="Задачи uwuwu:$SEED_N:Design;Задачи game-project-mock:2047:Design" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_MULTI" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # 2+ тика: оба проекта спавнятся каждый на своём исполнителе
# диагностика маршрутизации — по журналам моков (list endpoint честно
# фильтрует мёртвые: #1163, dead-сессии mock-2 в list не попадают;
# grep по номеру строки — tracing рендерит поля с ANSI-кодами)
M1="$(grep -c "#$SEED_N" "$LOG_MOCK" 2>/dev/null || true)"; M2="$(grep -c "#2047" "$LOG_MOCK2" 2>/dev/null || true)"
[ "$M1" -ge 1 ] || fail "мок-1 не получил сессию uwuwu (дефолт-маршрут сломан): журналов #$SEED_N нет"
[ "$M2" -ge 1 ] || fail "мок-2 не получил сессию game-project-mock (маршрутизация не работает): журналов #2047 нет"
grep -q "#2047" "$LOG_MOCK" && fail "кросс-маршрут: game-project-mock ушел на дефолтный исполнитель"
grep -q "#$SEED_N" "$LOG_MOCK2" && fail "кросс-маршрут: uwuwu ушел на mock2"
say "маршрутизация ок: uwuwu → мок-1, game-project-mock → мок-2 (без кроссов)"

# Инвариант lifecycle (#1248): create + начальный prompt — ОДИН исполнитель.
# Промпт в чужую сессию — HTTP 404 → action.failed в логе сервера (мок
# отвечает 404 до лога mock.prompt); каждая work-сессия получает свой
# начальный промпт на своём моке. Класс «lifecycle-вызов мимо роутера»
# закрыт стендом, а не разовым фиксом.
if grep -qa 'action.failed' "$LOG_SRV_MULTI"; then
  fail "action.failed при живых исполнителях (lifecycle мимо роутера?): $(grep -am1 'action.failed' "$LOG_SRV_MULTI")"
fi
python3 - "$LOG_MOCK" "$LOG_MOCK2" <<'PY' || fail "lifecycle-инвариант: create+начальный prompt на разных исполнителях"
import json, sys

def events(path):
    out = []
    for line in open(path, errors="ignore"):
        try:
            f = json.loads(line).get("fields")
        except Exception:
            continue
        if isinstance(f, dict):
            out.append(f)
    return out

def check(evs, num, label):
    created = [e for e in evs
               if e.get("event") == "mock.session_created"
               and f"#{num}" in str(e.get("title", ""))
               and "bootstrap" not in str(e.get("title", ""))]
    assert created, f"{label}: нет work-сессий #{num} (спавн не дошёл?)"
    prompted = {e.get("id") for e in evs if e.get("event") == "mock.prompt"}
    missing = sorted({e.get("id") for e in created if e.get("id") not in prompted})
    assert not missing, (
        f"{label}: work-сессии #{num} без начального промпта "
        f"на своём исполнителе: {missing}"
    )

check(events(sys.argv[1]), 2046, "mock1")
check(events(sys.argv[2]), 2047, "mock2")
print("[e2e] lifecycle-инвариант: create + начальный prompt на одном исполнителе (обе доски)")
PY
say "lifecycle-инвариант ок: create + начальный prompt — один исполнитель"

task_status_num() { mcp task_get "{\"number\":$1,\"project\":\"$2\"}" | python3 -c "
import json,sys
t = json.load(sys.stdin)['result']['content'][0]['text']
print(t.split(chr(10))[0].split('— ')[-1])" 2>/dev/null; }
# dead-детект + респавны мёртвой сессии 2047 → луп-гвард: поллинг вместо
# маргинального фиксированного окна (петле нужно ~6 тиков; дрейф тиков и
# параллельные стенды съедали фиксированные 40с)
ESCALATED=0
for _ in $(seq 1 18); do
  sleep 5
  if grep -q 'loop_escalated' "$LOG_SRV_MULTI" 2>/dev/null; then ESCALATED=1; break; fi
done
[ "$ESCALATED" -eq 1 ] || fail "нет loop_escalated за 90с (семантика респавн-петли красного исполнителя сломана)"
S2047="$(task_status_num 2047 game-project-mock)"
case "$S2047" in
  *attention*|*Needs*) say "красный executor: 2047 → Needs attention (луп-гвард сработал)" ;;
  *) fail "2047 не эскалировал в Needs attention, статус: [$S2047]" ;;
esac

# kill мок-2 (транспортная смерть): деградация union-скана по исполнителю
# (#1450 — отказ одного не морозит конвейер, событие
# sessions.list_reachable_failed вместо бывшего cup.list_sessions_failed);
# тик конвейера продолжает жить
BEFORE_TICKS=$(grep -c '"event":"tick.completed"' "$LOG_SRV_MULTI" || true)
kill "$MOCK2_PID" 2>/dev/null || true
sleep 25   # 2+ тика на отказе
AFTER_TICKS=$(grep -c '"event":"tick.completed"' "$LOG_SRV_MULTI" || true)
[ "$AFTER_TICKS" -gt "$BEFORE_TICKS" ] || fail "тик умер после отказа исполнителя (тик-луп встал)"
grep -q 'sessions.list_reachable_failed' "$LOG_SRV_MULTI" \
  || fail "нет деградации union-скана (sessions.list_reachable_failed не увиден)"
grep -q '"event":"dreamer.list_degraded"' "$LOG_SRV_MULTI" \
  || fail "нет dreamer.list_degraded (дример не отразил деградацию union-скана)"
curl -s --max-time 5 "http://127.0.0.1:$PORT_MOCK/api/session" >/dev/null || fail "мок-1 недоступен после отказа мок-2"
say "отказ исполнителя: деградация по исполнителю (#1450), дример по живому union, тик живёт ($BEFORE_TICKS → $AFTER_TICKS тиков)"
kill "$SRV_PID" "$MOCK_PID" "$MOCK2_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" "$MOCK2_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""; MOCK2_PID=""
sleep 1
say "фаза 3 ок: маршрутизация по проектам, отказ исполнителя без паралича"

say "фаза 4: гард «одна живая сессия на строку» — сирота в env держит спавн (#1163)"
# стек фазы 3 вычищен её хвостом; свой state с нуля
rm -f "$STATE"
# pre-create живой сеанс в env строки (сирота спавна/клейм): спавн держится
# вторым источником — list_sessions матчит директорию <env_root>/<row>.
# MOCK_PAGE_LIMIT=1: сервер итерирует пагинацию list (ревью Common-1) —
# гард обязан видеть сироту и в многостраничном списке
ENV_DIR="/home/operator/agents-env/$SEED_N"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 MOCK_PAGE_LIMIT=1 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
ORPHAN_RESP=$(curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session" \
  -H 'Content-Type: application/json' \
  -d "{\"title\":\"orphan-1163\",\"location\":{\"directory\":\"$ENV_DIR\"}}")
ORPHAN_ID=$(echo "$ORPHAN_RESP" | python3 -c "
import json,sys
d = json.load(sys.stdin)
row = d.get('data') or d
print(row.get('id',''))")
[ -n "$ORPHAN_ID" ] || fail "мок не создал сироту-сессию: [$ORPHAN_RESP]"
# конфиг фазы 4 — в ран-дир: state пишется config-adjacent; конфиг из ops/
# делал state общим между прогонами (server/ops/state.json ворктри,
# ревью #1231 раунд 4 Common)
CONFIG_P4="$RUN_DIR/config-memory-p4.toml"
sed "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|; s|http://127.0.0.1:8090|http://127.0.0.1:$PORT_SRV|" \
  ops/config.memory.toml > "$CONFIG_P4"
stand_append_oauth_section "$CONFIG_P4" "$PORT_SRV"
UWUWU_SERVER_CONFIG=$CONFIG_P4 UWUWU_HUB_DRIVER=memory PORT=$PORT_SRV UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_P4" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # 2+ тика: спавн держится гардом
SPAWNS=$(grep -oE '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_P4" | wc -l || true)
[ "$SPAWNS" -eq 0 ] || fail "спавн случился поверх живой сессии env (гард молчит): $SPAWNS"
grep -q '"event":"spawn.held_live_session"' "$LOG_SRV_P4" || fail "нет spawn.held_live_session (гард не сработал)"
say "гард держит: сирота в env, спавнов 0"
# релиз: удаляем сироту — спавн происходит
curl -s --max-time 5 -X DELETE "http://127.0.0.1:$PORT_MOCK/api/session/$ORPHAN_ID" >/dev/null
sleep 25   # тик после релиза
grep -q '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_P4" || fail "спавна нет после удаления сироты (гард перегораживает)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 4 ок: гард держит спавн при живой сессии env и отпускает после её смерти"

say "фаза 5: self-эхо в прод-геометрии — свой хвост срезается, чужой вердикт будит держащую сессию (#1204, #1237)"
# Гасим СВОИ остатки (pid-scoped: параллельные стенды соседних сессий
# не трогаем) и поднимаем медленный мок (акт 16с при тике 10с) — тайминг
# own-теста: свежий сеанс на первом wake-тике видит хвост из коммента
# предшественника (создан раньше его активности) — срезается тихо.
# Прод-геометрия (#1237): дев-сессия переезжает из Design в In Progress
# (семейная ячейка «Сессия dev»), wake-путь получает адресата.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
# #2682 S4: фаза 5 — два клиента. Мок идёт именованным фабричным
# клиентом (DCR client_name=uwuwu-stand, конфиг фазы несёт его в
# factory_actor_refs) и передаёт session в постах; shell-вызовы
# «владельца» остаются клиентом вне списка — прежние ожидания фаз.
CONFIG_ECHO="$RUN_DIR/config.echo.toml"
sed "s|http://127.0.0.1:8099|http://127.0.0.1:$PORT_MOCK|" \
  ops/config.memory.toml > "$CONFIG_ECHO"
stand_append_oauth_section "$CONFIG_ECHO" "$PORT_SRV" 'factory_actor_refs = ["uwuwu-stand"]'
TOKEN_FILE_MOCK="$RUN_DIR/mcp-token-mock"
# #2155: акт мока на 11 с при тике 10 с давал запас около секунды —
# опоздавший тик терял срез, два опоздания роняли пре-регистр. Тик 5 с
# недоступен: validate_runtime держит poll_sec >= 10; тот же запас 6 с
# достигается сдвигом акта на 16 с. Ассерт и пре-регистр не трогаем.
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE_MOCK" MOCK_STEP_MS=16000 MOCK_MCP_WITH_SESSION=1 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG_ECHO UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:Design" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_ECHO" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE_MOCK" "uwuwu-stand"
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# Цикл Design → … → Review на дефолтных approve с лагом актов: дев-сессия
# продолжается в In Progress (семейная ячейка), собственные комменты
# срезаются на wake-тиках (wakeup.self_echo_sliced), чужой вердикт
# план-ревью доезжает до продолжающейся сессии: на границе дева — событием
# своей ветки stage.dev_boundary_prompt_delivered, в остальных раундах —
# wakeup.delivered (#1993).
SEEN_OK=0
while [ $SEEN_OK -lt 72 ]; do
  SEEN_OK=$((SEEN_OK + 1))
  sleep 5
  S="$(task_status || true)"
  case "$S" in
    *Review) say "цикл замкнут: $S"; break ;;
    *attention*|*Needs*) fail "строка в $S" ;;
  esac
done
case "$S" in *Review) ;; *) fail "цикл не замкнут за 6 мин, статус: $S";; esac
sleep 12   # окно эха: тик после idle-фазы последних актов
# Числа пре-зарегистрированы до прогона (#1237): delivered == 1 (вердикт
# план-ревью → продолжающаяся дев-сессия; 0 = per-slot-регресс, >1 = эхо),
# sliced >= 3 (свой план-коммент в первом wake-тике продолжающейся сессии +
# хвосты свежих result/тест-сессий). Иное число — разбор причины, не правка
# ассерта.
DELIVERED=$(grep -cE '"event":"(wakeup\.delivered|stage\.dev_boundary_prompt_delivered)"' "$LOG_SRV_ECHO" || true)
SLICED=$(grep -c '"event":"wakeup.self_echo_sliced"' "$LOG_SRV_ECHO" || true)
[ "$SLICED" -ge 3 ] || fail "own-срезов: $SLICED (ожидалось >=3 — план-коммент + хвосты свежих result/тест-сессий)"
[ "$DELIVERED" -eq 1 ] || fail "доставок: $DELIVERED (ожидается ровно 1 — вердикт план-ревью продолжающейся сессии; 0 = per-slot-регресс, >1 = эхо)"
# #2682 S4 wiring: фабричный список поднялся на старте, а именованный
# мок с session ни разу не получил отказ обязательности.
grep -q '"event":"oauth.factory_clients"' "$LOG_SRV_ECHO" || fail "нет стартовой строки фабричных клиентов (список фазы 5 не поднялся)"
SESSION_REQUIRED=$(grep -c '"event":"comment.session_required"' "$LOG_SRV_ECHO" || true)
[ "$SESSION_REQUIRED" -eq 0 ] || fail "отказов session_required: $SESSION_REQUIRED (мок обязан передавать session)"
say "фаза 5 ок: sliced=$SLICED, delivered=$DELIVERED — свой хвост срезается, чужой вердикт будит держащую сессию"

# #1710: изоляция ревью-стадий на живом цикле — три независимых поля-носителя
# дают три разные сессии; тайтл каждой несёт эмодзи своей стадии (#1212).
REVIEW_SESS=""
for SLOT in PlanReview ResultReview TestReview; do
  SPAWNS=$(grep -c '"event":"spawn.done","number":'$SEED_N',"slot":"'$SLOT'"' "$LOG_SRV_ECHO" || true)
  [ "$SPAWNS" -eq 1 ] || fail "$SLOT-спавнов: $SPAWNS (ожидается 1 — #1710)"
  ID=$(grep -o '"event":"spawn.done","number":'$SEED_N',"slot":"'$SLOT'"[^}]*' "$LOG_SRV_ECHO" \
    | head -1 | grep -o '"session":"[^"]*"' | head -1 | sed 's/"session":"//;s/"//' || true)
  [ -n "$ID" ] || fail "$SLOT-сессия не заспавнена (#1710)"
  REVIEW_SESS="$REVIEW_SESS $ID"
done
set -- $REVIEW_SESS
[ "$1" != "$2" ] && [ "$1" != "$3" ] && [ "$2" != "$3" ] \
  || fail "ревью-стадии шарят сессию (#1710): $REVIEW_SESS"
curl -s --max-time 5 "http://127.0.0.1:$PORT_MOCK/api/session" >"$RUN_DIR/sessions-1710.json"
python3 - "$RUN_DIR/sessions-1710.json" "$1" "$2" "$3" <<'PY' || fail "тайтлы ревью-сессий не соответствуют стадиям (#1710)"
import json, sys
by_id = {s["id"]: s.get("title", "") for s in json.load(open(sys.argv[1])).get("data", [])}
for session_id, emoji in zip(sys.argv[2:], ("🔍", "🔬", "🧫")):
    title = by_id.get(session_id, "")
    assert emoji in title, f"{session_id}: {title!r} без маркера {emoji}"
PY
say "фаза 5+#1710 ок: три разные ревью-сессии с маркерами 🔍/🔬/🧫"

say "фаза 6: слепой hold — список исполнителя недоступен, спавн без зрения невозможен (#1263)"
# Гасим СВОИ остатки (pid-scoped); мок НЕ поднимаем — union-скан падает
# на каждом тике, инверсия деградации держит спавн до восстановления
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_BLIND="$RUN_DIR/server-blind.log"
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_BLIND" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # 2+ тика на слепоте: спавн держится
SPAWNS=$(grep -oE '"event":"spawn.done"' "$LOG_SRV_BLIND" | wc -l || true)
[ "$SPAWNS" -eq 0 ] || fail "спавн случился при недоступном исполнителе (слепой спавн): $SPAWNS"
grep -q '"event":"spawn.held_blind_scan"' "$LOG_SRV_BLIND" \
  || fail "нет spawn.held_blind_scan (слепой hold не сработал)"
grep -q '"event":"tick.completed"' "$LOG_SRV_BLIND" || fail "тик умер на слепоте"
say "слепой hold держит: исполнитель недоступен, спавнов 0, тик живёт"
# восстановление: мок возвращаем — спавн происходит
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 25
grep -q '"event":"spawn.done"' "$LOG_SRV_BLIND" \
  || fail "спавна нет после возврата исполнителя (hold перегораживает)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 6 ок: слепой hold держит спавн при мёртвом исполнителе и отпускает после возврата"

say "фаза 7: gate-заглушка #1160 — исполнитель жив, но гейт отдаёт HTML «Войти» (без-cookie): спавн держится"
# Отличие от фазы 6: HTTP отвечает 200 — до фикса call() молча парсил HTML
# в Null и скан был «успешно пуст» (Ok(пусто) → спавн насквозь). Контракт
# фикса: Err сниффа → strict-скан Err → hold; после снятия заглушки спавн.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_GATE="$RUN_DIR/server-gate.log"
MOCK_MODE=gate MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_GATE" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 25   # 2+ тика в окне заглушки: спавн держится
SPAWNS=$(grep -oE '"event":"spawn.done"' "$LOG_SRV_GATE" | wc -l || true)
[ "$SPAWNS" -eq 0 ] || fail "спавн случился в окне заглушки (HTML прошёл как «успешно пусто»): $SPAWNS"
grep -q '"event":"spawn.held_blind_scan"' "$LOG_SRV_GATE" \
  || fail "нет spawn.held_blind_scan на gate-заглушке (скан не дал Err?)"
grep -q '"event":"tick.completed"' "$LOG_SRV_GATE" || fail "тик умер на заглушке"
grep -q 'gate HTML-заглушка' "$LOG_SRV_GATE" \
  || say "примечание: маркер «gate HTML-заглушка» не найден в логе (Err может идти статусным чеком 405 на POST — ок)"
say "gate-заглушка держит: спавнов 0, hold сработал, тик живёт"
# восстановление: заглушку снимаем (мок в plain) — спавн происходит
kill "$MOCK_PID" 2>/dev/null || true
wait "$MOCK_PID" 2>/dev/null || true
MOCK_PID=""
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 25
grep -q '"event":"spawn.done"' "$LOG_SRV_GATE" \
  || fail "спавна нет после снятия заглушки (hold перегораживает)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 7 ок: окно gate-заглушки держит спавн и отпускает после снятия (#1160)"

say "фаза 8: преемпшен CUP — понижение приоритета busy-актива отдаёт слот (#1259)"
# свой стек (фаза 5 вычищена своим хвостом) и свой конфиг с капом 1:
# один слот — жертва держит, кандидат ждёт; мок busy — жертва не отвечает
CONFIG_PREEMPT="$RUN_DIR/config.preempt.toml"
cat > "$CONFIG_PREEMPT" <<EOF
mode = "live"
poll_sec = 10
port = $PORT_SRV

[policy]
cup = 1
peak = { enabled = false, start_min = 0, end_min = 0 }

[[project]]
name = "uwuwu"
repo = "yurvon-screamo/uwuwu-agent"
checkout = "/home/operator/uwuwu-agent"
env_root = "/home/operator/agents-env"
EOF
stand_append_runtime_sections "$CONFIG_PREEMPT"
stand_append_oauth_section "$CONFIG_PREEMPT" "$PORT_SRV"
rm -f "$STATE"
LOG_SRV_PRE="$RUN_DIR/server-preempt.log"
MOCK_MODE=busy MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG_PREEMPT UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2046:In Progress:High;2048:In Progress:High;2049:In Progress:High;2050:In Progress:High" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_PRE" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# тики до HeldCup: жертва 2046 спавнится и busy (не отвечает), кандидат
# 2048 held — high-жертва не гасится (can_preempt false) → cup.preempt.no_victim
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"cup.preempt.no_victim"' "$LOG_SRV_PRE" && break
done
grep -q '"event":"cup.preempt.no_victim"' "$LOG_SRV_PRE" \
  || fail "кандидат не достиг HeldCup (нет no_victim за минуту)"
SPAWN2046=$(grep -oE '"event":"spawn.done","number":2046,"slot":"Dev"' "$LOG_SRV_PRE" | wc -l || true)
[ "$SPAWN2046" -ge 1 ] || fail "жертва 2046 не заспавнена"
say "held-фаза ок: high-жертва держит слот (no_victim), спавнов кандидата 0"
# владелец понижает приоритет busy-актива: high → low
mcp task_edit '{"number":2046,"project":"uwuwu","priority":"low"}' | grep -q '"isError":false' \
  || fail "task_edit priority не применился (мок-hub не носит приоритет?)"
# ближайший тик: cup.preempt (abort+delete жертвы) → слот кандидату
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"cup.preempt"' "$LOG_SRV_PRE" && break
done
grep -q '"event":"cup.preempt","waiter":2048,"victim":2046' "$LOG_SRV_PRE" \
  || fail "cup.preempt не случился (waiter 2048 / victim 2046)"
grep -q '"event":"cup.preempt.cleared_cell"' "$LOG_SRV_PRE" \
  || fail "гашение не чистит ячейку жертвы (cup.preempt.cleared_cell отсутствует)"
grep -q '"event":"spawn.done","number":2048,"slot":"Dev"' "$LOG_SRV_PRE" \
  || fail "кандидат 2048 не получил слот после преемпшена"
grep -q 'mock.session_aborted' "$LOG_MOCK" \
  || fail "abort-рута исполнителя не дёрнулась"
LEFT=$(curl -s --max-time 5 "http://127.0.0.1:$PORT_MOCK/api/session" | grep -c '"title":"#2046 ' || true)
[ "$LEFT" -eq 0 ] || fail "жертва 2046 не удалена с исполнителя (delete пропущен?)"
grep -q '"preempts":1,' "$LOG_SRV_PRE" || fail "tick.completed не несёт preempts=1"
grep -q 'loop_escalated' "$LOG_SRV_PRE" && fail "луп-гвард эскалировал"
say "#1412: гашение — сброс ячейки и луп-гварда (cup.preempt.cleared_cell), 2048 заспавнена; ×5-цикл — unit-тест cup_preempt_wave"
# Волна 2 (#1412): 2049 High гасит 2048 (can_preempt High/Low). Гвард 2048
# к этому моменту = 1 (один спавн), поэтому эскалации нет; сброс гварда
# 2046 произошёл в первой волне. ×5-контракт — unit-тест cup_preempt_wave.
mcp task_edit '{"number":2048,"project":"uwuwu","priority":"low"}' | grep -q '"isError":false' \
  || fail "task_edit priority 2048 не применился"
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  [ "$(grep -c '"event":"cup.preempt"' "$LOG_SRV_PRE" || true)" -ge 2 ] && break
done
[ "$(grep -c '"event":"cup.preempt"' "$LOG_SRV_PRE" || true)" -ge 2 ] \
  || fail "вторая волна: 2049 не гасит 2048 (второго cup.preempt нет)"
grep -q '"event":"cup.preempt","waiter":2049,"victim":2048' "$LOG_SRV_PRE" \
  || fail "вторая волна: waiter/victim не 2049/2048"
grep -q '"event":"spawn.done","number":2049,"slot":"Dev"' "$LOG_SRV_PRE" \
  || fail "кандидат 2049 не получил слот после второй волны"
grep -q 'loop_escalated' "$LOG_SRV_PRE" && fail "луп-гвард эскалировал на второй волне (фикс сломан)"
say "#1412: вторая волна — 2049 гасит 2048, эскалаций нет"
# Волна 3 (#1412, low #6): 2050 High гасит 2049 (can_preempt High/Low) —
# третий преемпшен за окно → IncidentLoudness достигает порога 3 и шлёт
# cup.preempt_unnotified (notify в e2e не настроен → off-ветка).
mcp task_edit '{"number":2049,"project":"uwuwu","priority":"low"}' | grep -q '"isError":false' \
  || fail "task_edit priority 2049 не применился"
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  [ "$(grep -c '"event":"cup.preempt"' "$LOG_SRV_PRE" || true)" -ge 3 ] && break
done
[ "$(grep -c '"event":"cup.preempt"' "$LOG_SRV_PRE" || true)" -ge 3 ] \
  || fail "третья волна: 2050 не гасит 2049 (третьего cup.preempt нет)"
grep -q '"event":"cup.preempt","waiter":2050,"victim":2049' "$LOG_SRV_PRE" \
  || fail "третья волна: waiter/victim не 2050/2049"
grep -q '"event":"spawn.done","number":2050,"slot":"Dev"' "$LOG_SRV_PRE" \
  || fail "кандидат 2050 не получил слот после третьей волны"
# Сигнал IncidentLoudness пишется тем же тиком, что и третий преемпшен,
# но строкой позже: прямая проба сразу после cup.preempt ловит окно между
# записями лога и краснеет на зелёном контуре (проба тестера #1884).
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1)); sleep 1
  grep -q '"event":"cup.preempt_unnotified"' "$LOG_SRV_PRE" && break
done
grep -q '"event":"cup.preempt_unnotified"' "$LOG_SRV_PRE" \
  || fail "IncidentLoudness не достиг порога 3 (cup.preempt_unnotified отсутствует)"
grep -q 'loop_escalated' "$LOG_SRV_PRE" && fail "луп-гвард эскалировал на третьей волне (фикс сломан)"
say "#1412: третья волна — 2050 гасит 2049, IncidentLoudness → cup.preempt_unnotified, эскалаций нет"
# pid-scoped зачистка (конвенция #1263): чужие стенды не трогаем
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
say "фаза 8 ок: понижение приоритета отдало слот (2046 abort+delete, 2048 заспавнен); #1412: волна 2 (2048 гасится 2049), жертва возвращается plain-спавном, эскалаций нет"

say "фаза 10: дример #1306 — revival отдрименной сессии даёт повторный прогон в ту же дример-сессию (ADR-005 1:1)"
# Свой стек: свежий мок (agent — ходы завершаются с outcome+токенами),
# свежий state. Время — стендовой ручкой /age (updated_ms -= ms): сессия
# «уснула» 31+ минут назад без реального ожидания. Работа дримера видна
# по событиям dreamer.spawned/dreamer.wakeup в логе сервера и state.json.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_DREAM="$RUN_DIR/server-dream.log"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_DREAM" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# Сид дримера обязан отработать ДО создания рабочей сессии: иначе первый
# же проход помечает её с состаренным updated_ms, и кандидат недостижим
# (гонка #2434: сид в сайдкаре второго тика).
SEEN=0
while [ $SEEN -lt 6 ]; do
  grep -q '"event":"dreamer.sessions_seeded"' "$LOG_SRV_DREAM" && break
  SEEN=$((SEEN + 1)); sleep 5
done
grep -q '"event":"dreamer.sessions_seeded"' "$LOG_SRV_DREAM" \
  || fail "сид дримера не отработал до создания рабочей сессии"
# юзер: рабочая сессия отработала (финал, токены > 0)
WORK_RESP=$(curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session" \
  -H 'Content-Type: application/json' -d '{"title":"dream-work-1306"}')
WORK_ID=$(echo "$WORK_RESP" | python3 -c "
import json,sys
d = json.load(sys.stdin)
row = d.get('data') or d
print(row.get('id',''))")
[ -n "$WORK_ID" ] || fail "мок не создал work-сессию: [$WORK_RESP]"
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/prompt" \
  -H 'Content-Type: application/json' -d '{"text":"поработал над задачей"}' >/dev/null
sleep 1   # акт 300мс: outcome succeeded, токены
# сессия уснула 31+ минут назад → дример обязан спавнить носителя
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/age" \
  -H 'Content-Type: application/json' -d '{"ms":1900000}' >/dev/null
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" && break
done
grep -q '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" \
  || fail "дример не спавнил носителя по уснувшей сессии (кандидат не найден?)"
DREAM_ID=$(curl -s --max-time 5 "http://127.0.0.1:$PORT_MOCK/api/session" | python3 -c "
import json,sys
dreams = [s['id'] for s in json.load(sys.stdin).get('data', []) if s.get('agent') == 'dreamer']
print(dreams[0] if dreams else '')")
[ -n "$DREAM_ID" ] || fail "спавна нет на исполнителе (сессии agent=dreamer нет)"
# сайдкар-мутации (метка/линк) сбрасываются save'ом СЛЕДУЮЩЕГО main-тика
# (pre-existing паттерн, ревью #1306) — ждём флаш в файл, не читаем сразу
STATE_OK=0
for _ in $(seq 1 6); do
  sleep 5
  python3 - "$STATE" "$WORK_ID" "$DREAM_ID" <<'PY' 2>/dev/null && STATE_OK=1 && break
import json, sys
st = json.load(open(sys.argv[1]))
work, dream = sys.argv[2], sys.argv[3]
assert st["dreamer_links"].get(work) == dream, "линк ещё не слился"
assert work in st["dreamer"], "watermark ещё не слился"
PY
done
[ "$STATE_OK" -eq 1 ] || fail "state после первого дрима неверен (watermark/линк не записаны)"
python3 - "$STATE" "$WORK_ID" "$DREAM_ID" <<'PY' || fail "state после первого дрима неверен"
import json, sys
st = json.load(open(sys.argv[1]))
work, dream = sys.argv[2], sys.argv[3]
assert st["dreamer_links"].get(work) == dream, f"линк 1:1 не записан: {st['dreamer_links']}"
assert work in st["dreamer"], f"watermark не записан: {st['dreamer']}"
print("[e2e] первый дрим: носитель заспавнен, watermark+линк в state")
PY
say "первый дрим ок: носитель $DREAM_ID, watermark+линк записаны"
# revival: юзер дописывает в отдрименную сессию → снова уснула → wakeup
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/prompt" \
  -H 'Content-Type: application/json' -d '{"text":"дополнение после дрима"}' >/dev/null
sleep 1
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$WORK_ID/age" \
  -H 'Content-Type: application/json' -d '{"ms":1900000}' >/dev/null
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"dreamer.wakeup"' "$LOG_SRV_DREAM" && break
done
grep -q '"event":"dreamer.wakeup"' "$LOG_SRV_DREAM" \
  || fail "revival отдрименной сессии не дал повторного прогона (баг #1306 жив?)"
SPAWNS=$(grep -c '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" || true)
[ "$SPAWNS" -eq 1 ] || fail "revival породил новый спавн (инвариант 1:1 сломан): $SPAWNS"
SESSIONS=$(curl -s --max-time 5 "http://127.0.0.1:$PORT_MOCK/api/session" | python3 -c "
import json,sys
print(len(json.load(sys.stdin).get('data', [])))")
[ "$SESSIONS" -eq 2 ] || fail "на исполнителе лишние сессии (новый носитель?): $SESSIONS"
STATE_OK=0
for _ in $(seq 1 6); do
  sleep 5
  python3 - "$STATE" "$WORK_ID" "$DREAM_ID" <<'PY' 2>/dev/null && STATE_OK=1 && break
import json, sys
st = json.load(open(sys.argv[1]))
work, dream = sys.argv[2], sys.argv[3]
assert st["dreamer_links"].get(work) == dream, "линк ещё не слился/перезаписан"
PY
done
[ "$STATE_OK" -eq 1 ] || fail "state после revival неверен (линк перезаписан?)"
python3 - "$STATE" "$WORK_ID" "$DREAM_ID" <<'PY' || fail "state после revival неверен"
import json, sys
st = json.load(open(sys.argv[1]))
work, dream = sys.argv[2], sys.argv[3]
assert st["dreamer_links"].get(work) == dream, f"линк перезаписан (не 1:1): {st['dreamer_links']}"
print("[e2e] revival: wakeup той же дример-сессии, линк не менялся")
PY
# контроль зелёного фона: без revival — тишина на 2+ тиках
sleep 25
WAKEUPS=$(grep -c '"event":"dreamer.wakeup"' "$LOG_SRV_DREAM" || true)
[ "$WAKEUPS" -eq 1 ] || fail "без revival дример не молчит (wakeup'ов: $WAKEUPS)"
SPAWNS=$(grep -c '"event":"dreamer.spawned"' "$LOG_SRV_DREAM" || true)
[ "$SPAWNS" -eq 1 ] || fail "без revival дример спавнит (спавнов: $SPAWNS)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 10 ок: revival → wakeup той же сессии (1:1), без revival — тишина"

say "фаза 11: phantom-записи носителя → громкий отказ MCP-мутации (#1331)"
wait_srv() { # /health (liveness без секретов, #2318) до готовности (≤20с)
  for _ in $(seq 1 20); do
    curl -s --max-time 2 \
      "http://127.0.0.1:$PORT_SRV/health" | grep -q . && return 0
    sleep 1
  done
  return 1
}
LOG_SRV_PHANTOM="$RUN_DIR/server-phantom.log"
LOG_SRV_HONEST="$RUN_DIR/server-honest.log"
# ветка фантома: носитель отвечает успехом и ничего не записывает —
# контрольное чтение юзкейса обязано превращать «успех» в громкий отказ
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=observe \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:Analys" UWUWU_MOCK_PHANTOM_WRITES=1 RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_PHANTOM" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
wait_srv || fail "фантом-сервер не поднялся (health тишина)"
sleep 1
CREATED=$(mcp task_create '{"title":"t: phantom probe","body":"## Постановка\n\nprobe-1331\n","priority":"low","automerge":true}')
PH_N=$(printf '%s' "$CREATED" | python3 -c "
import json,sys
t = json.load(sys.stdin)['result']['content'][0]['text']
print(t.split('#')[1].split(' ')[0])") || fail "create на фантом-стенде не отдал номер: $CREATED"
BODY_RESP=$(mcp task_body "{\"number\":$PH_N,\"body\":\"## Постановка\n\nфантомное тело\n\"}")
printf '%s' "$BODY_RESP" | grep -q '"isError":true' \
  || fail "task_body на фантоме не отказал: $BODY_RESP"
printf '%s' "$BODY_RESP" | grep -q 'was not confirmed' \
  || fail "текст отказа body без вердикта контрольного чтения: $BODY_RESP"
COMMENT_RESP=$(mcp task_comment "{\"number\":$PH_N,\"text\":\"probe-1331\"}")
printf '%s' "$COMMENT_RESP" | grep -q '"isError":true' \
  || fail "task_comment на фантоме не отказал: $COMMENT_RESP"
printf '%s' "$COMMENT_RESP" | grep -q 'was not confirmed' \
  || fail "текст отказа comment без вердикта контрольного чтения: $COMMENT_RESP"
EDIT_RESP=$(mcp task_edit "{\"number\":$PH_N,\"branch\":\"work/task-1331\"}")
printf '%s' "$EDIT_RESP" | grep -q '"isError":true' \
  || fail "task_edit(branch) на фантоме не отказал: $EDIT_RESP"
printf '%s' "$EDIT_RESP" | grep -q 'was not confirmed' \
  || fail "текст отказа edit без вердикта контрольного чтения: $EDIT_RESP"
# статусная ветка (#1437): phantom set_status → громкий отказ с вердиктом
# контрольного чтения — врущая квитанция «обновлена» на статусе невозможна.
# Ребро Analys → Todo — легальный выход из Analys после сноса этапа
# Review Analys (#2981; uwuwu#3302: мёртвое имя рвало матрицей раньше
# фантом-вердикта)
EDIT_STATUS_RESP=$(mcp task_edit "{\"number\":$PH_N,\"status\":\"Todo\"}")
printf '%s' "$EDIT_STATUS_RESP" | grep -q '"isError":true' \
  || fail "task_edit(status) на фантоме не отказал: $EDIT_STATUS_RESP"
printf '%s' "$EDIT_STATUS_RESP" | grep -q 'not confirmed' \
  || fail "текст отказа статусной записи без вердикта контрольного чтения: $EDIT_STATUS_RESP"
CARRIER=$(mcp task_get "{\"number\":$PH_N}")
printf '%s' "$CARRIER" | grep -q 'фантомное тело' \
  && fail "фантомная запись попала в носитель: $CARRIER"
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
sleep 1
say "phantom-ветка ок: body/comment/edit громко отказали, носитель чист"
# ветка честного носителя: тот же юзкейс без флага — успех без маркера
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=observe \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:Analys" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_HONEST" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
wait_srv || fail "честный сервер не поднялся (health тишина)"
sleep 1
CREATED=$(mcp task_create '{"title":"t: honest probe","body":"## Постановка\n\nprobe-1331\n","priority":"low","automerge":true}')
H_N=$(printf '%s' "$CREATED" | python3 -c "
import json,sys
t = json.load(sys.stdin)['result']['content'][0]['text']
print(t.split('#')[1].split(' ')[0])") || fail "create на честном стенде не отдал номер: $CREATED"
HONEST=$(mcp task_body "{\"number\":$H_N,\"body\":\"## Постановка\n\nчестное тело\n\"}")
printf '%s' "$HONEST" | grep -q 'replaced' || fail "task_body на честном носителе отказал: $HONEST"
printf '%s' "$HONEST" | grep -q 'delivery not confirmed' \
  && fail "честная запись получила маркер непроверенности: $HONEST"
HONEST_C=$(mcp task_comment "{\"number\":$H_N,\"text\":\"probe-ok\"}")
printf '%s' "$HONEST_C" | grep -q 'comment posted to' \
  || fail "task_comment на честном носителе отказал: $HONEST_C"
# статусная квитанция честного носителя (#1437): подтверждение в тексте.
# Легальное ребро Analys → Todo (этап Review Analys снесён, #2981)
HONEST_S=$(mcp task_edit "{\"number\":$H_N,\"status\":\"Todo\"}")
printf '%s' "$HONEST_S" | grep -q 'carrier confirms' \
  || fail "честная статусная запись без подтверждения в квитанции: $HONEST_S"
kill "$SRV_PID" 2>/dev/null || true; wait "$SRV_PID" 2>/dev/null || true; SRV_PID=""
sleep 1
say "фаза 11 ок: фантом → громкий отказ, честный носитель → успех без маркера"

say "фаза 12: lost-сессия #1288 — десинк (доставка 404 при живом списке) → счётчик → Needs attention"
# Стек фазы 11 вычищен её хвостом; свой state. AFTER=1: начальный
# спавн-промпт успешен, вся дальнейшая доставка (пин агента + prompt)
# → 404 при живом list — serve-рассинхрон инцидента #16 («проба Alive,
# доставка отказывает»). Потеря по сталл-пути (age-ручка): инцидент #16
# ретраил именно сталл-пинг (тик-интервал).
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_LOST="$RUN_DIR/server-lost.log"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 MOCK_PROMPT_404_AFTER=1 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_LOST" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  grep -q '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_LOST" && break
done
grep -q '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_LOST" \
  || fail "спавна dev-сессии нет (стенд не поднялся): лог $LOG_SRV_LOST"
# сессия «замерла» 31+ минут назад → сталл-пинг на каждом тике
# (mark_stall_ping при Err не пишется) — доставка 404 раз за тик
LOST_SESSION=$(grep -oE '"session":"ses_mock[0-9a-f]+"' "$LOG_SRV_LOST" | head -1 | cut -d'"' -f4)
[ -n "$LOST_SESSION" ] || fail "session id спавна не найден в логе"
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$LOST_SESSION/age" \
  -H 'Content-Type: application/json' -d '{"ms": 1900000}' >/dev/null
# порог 3 подряд → lost.escalated
SEEN=0
while [ $SEEN -lt 18 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  grep -q '"event":"lost.escalated"' "$LOG_SRV_LOST" && break
done
grep -q '"event":"lost.escalated"' "$LOG_SRV_LOST" \
  || fail "нет lost.escalated за 90с (десинк-парковка не сработала)"
S="$(task_status)"
case "$S" in
  *attention*|*Needs*) say "строка запаркована: $S" ;;
  *) fail "строка не в Needs attention после lost.escalated: $S" ;;
esac
mcp task_get "{\"number\":$SEED_N}" | grep -q 'Session lost' \
  || fail "нет коммента с причиной парковки на строке"
# анти-дубль: respawn при живом списке запрещён — спавн ровно один
SPAWNS=$(grep -c '"event":"spawn.done"' "$LOG_SRV_LOST" || true)
[ "$SPAWNS" -eq 1 ] || fail "анти-дубль сломан: спавнов $SPAWNS (ожидается 1)"
grep -q '"event":"delivery.session_lost"' "$LOG_SRV_LOST" \
  || fail "нет события delivery.session_lost (классификация не работает)"
# петля остановлена: после парковки новых lost-доставок нет
sleep 21
LOST_TOTAL=$(grep -c '"event":"delivery.session_lost"' "$LOG_SRV_LOST" || true)
[ "$LOST_TOTAL" -le 4 ] || fail "ретрай-петля не остановлена после парковки: lost-доставок $LOST_TOTAL"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 12 ок: доставка 404 при живом списке — счётчик 3, парковка с причиной, respawn запрещён, петля остановлена"

say "фаза 13: lost-resurrection #1288 — сессия скрыта из list, доставка 404 → respawn-петля"
# lost-ручка (POST /api/lost, включается ПОСЛЕ спавна): сессия ячейки
# скрыта из list, GET 200 (probe Alive), prompt/switch_agent → 404.
# lost-рука видит «сессии нет в списке» → resurrection гвардами
# Dead-ветки; 404 свежих спавнов — сирота-делит (анти-ре-энтри),
# луп-гвард >4 паркует («Respawn loop», юнит-класс T2 живьём).
rm -f "$STATE"
LOG_SRV_LRES="$RUN_DIR/server-lres.log"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=1500 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$SEED_N:In Progress" RUST_LOG=info \
  "$BIN_SRV" >"$LOG_SRV_LRES" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  grep -q '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_LRES" && break
done
grep -q '"event":"spawn.done","number":'$SEED_N "$LOG_SRV_LRES" \
  || fail "спавна нет в lost-resurrection-фазе: лог $LOG_SRV_LRES"
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/lost" \
  -H 'Content-Type: application/json' \
  -d "{\"directory\": \"/home/operator/agents-env/$SEED_N/repo\"}" >/dev/null
LOST_SESSION=$(grep -oE '"session":"ses_mock[0-9a-f]+"' "$LOG_SRV_LRES" | head -1 | cut -d'"' -f4)
curl -s --max-time 5 -X POST "http://127.0.0.1:$PORT_MOCK/api/session/$LOST_SESSION/age" \
  -H 'Content-Type: application/json' -d '{"ms": 1900000}' >/dev/null
SEEN=0
while [ $SEEN -lt 24 ]; do
  SEEN=$((SEEN + 1)); sleep 5
  grep -q '"event":"respawn.loop_escalated"' "$LOG_SRV_LRES" && break
done
grep -q '"event":"respawn.loop_escalated"' "$LOG_SRV_LRES" \
  || fail "нет respawn.loop_escalated за 120с (lost-resurrection не вошла в луп-гвард)"
grep -q '"event":"delivery.session_lost"' "$LOG_SRV_LRES" \
  || fail "нет delivery.session_lost (lost-рука не маршрутизировала?)"
S="$(task_status)"
case "$S" in
  *attention*|*Needs*) say "луп-гвард запарковал: $S" ;;
  *) fail "строка не в Needs attention после respawn-петли: $S" ;;
esac
mcp task_get "{\"number\":$SEED_N}" | grep -q 'Respawn loop' \
  || fail "нет коммента «Respawn loop» на строке"
# анти-ре-энтри: одна respawn-попытка за тик — create/delete пары чисты
# (bootstrap+work пары + сироты; deleted = created - живые work-сессии)
CREATED=$(grep -c '"event":"mock.session_created"' "$LOG_MOCK" || true)
DELETED=$(grep -c '"event":"mock.session_deleted"' "$LOG_MOCK" || true)
[ "$DELETED" -ge 4 ] || fail "сироты не делитятся (deleted: $DELETED)"
[ "$CREATED" -eq "$((DELETED + 1))" ] \
  || fail "рассинхрон create/delete: created=$CREATED deleted=$DELETED"
DEADS=$(grep -c '"event":"wakeup.dead_session"' "$LOG_SRV_LRES" || true)
[ "$DEADS" -ge 4 ] || fail "resurrection-попыток меньше порога: $DEADS"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 13 ок: lost-resurrection через lost-руку, луп-гвард парковал, сироты чисты, попытка одна за тик"

say "фаза 14: env-gc #1431 — observe логирует кандидатов, live сносит по вердикту мока"

# env-gc: candidates из снапшота доски (терминальная + закрытие > часа),
# снос — bootstrap в чекауте + прямой shell скрипта (без slash-команд
# и LLM-поворотов, #1526 — user-сообщения «ENV-GC …» вырезаны), вердикты —
# stdout shell-сообщения (parse-all).
# 2060 закрыта 3 суток назад (кандидат), 2061 — сегодня (свежая);
# done-сиды CUP не занимают, тик терминальные строки не спавнит
CONFIG_EGC="$RUN_DIR/config.egc.toml"
cat > "$CONFIG_EGC" <<EOF
mode = "live"
poll_sec = 10
env_gc_hours = 1
env_gc_observe = false
port = $PORT_SRV

[policy]
cup = 1
peak = { enabled = false, start_min = 0, end_min = 0 }

[[project]]
name = "uwuwu"
repo = "yurvon-screamo/uwuwu-agent"
checkout = "/home/operator/uwuwu-agent"
env_root = "/home/operator/agents-env"
EOF
stand_append_runtime_sections "$CONFIG_EGC"
stand_append_oauth_section "$CONFIG_EGC" "$PORT_SRV"
EGC_SEED="Задачи uwuwu:2060:Done:low:3;Задачи uwuwu:2061:Done:low:0;Задачи uwuwu:2062:Done:low:3"

# 14a: observe-гейт (env_gc_observe = true): кандидаты в логе, команд нет
sed 's/env_gc_observe = false/env_gc_observe = true/' "$CONFIG_EGC" > "$CONFIG_EGC.obs"
rm -f "$STATE"
LOG_SRV_EGC="$RUN_DIR/server-egc.log"
MOCK_MODE=idle MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=100 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG="$CONFIG_EGC.obs" UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$EGC_SEED" RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_EGC" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 10 ]; do
  SEEN=$((SEEN + 1)); sleep 4
  grep -q '"event":"env.gc.observe"' "$LOG_SRV_EGC" && break
done
grep -q '"event":"env.gc.observe"' "$LOG_SRV_EGC" \
  || fail "observe-env-gc не показал кандидатов (env.gc.observe нет за 40с)"
grep -q 'mock.shell' "$LOG_MOCK" \
  && fail "observe-env-gc диспатчит shell (мутация в observe)"
say "14a ок: observe показал кандидата, команд нет"

# 14b: live — прямой shell (#1526): ОДИН shell-вызов скрипта со всеми
# строками-кандидатами, вердикты обеих через мок, свежая строка не тронута.
# MOCK_CMD_DELAY_MS=25000 — shell держится дольше общего клиентского
# таймаута 20с: per-request бюджет прохода должен его довезти, цикл
# переживает медленный shell.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
rm -f "$STATE"
MOCK_MODE=idle MOCK_PORT=$PORT_MOCK MOCK_STEP_MS=100 MOCK_CMD_DELAY_MS=25000 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
T14B_START=$(date +%s)
UWUWU_SERVER_CONFIG="$CONFIG_EGC" UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="$EGC_SEED" RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_EGC" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 45 ]; do
  SEEN=$((SEEN + 1)); sleep 4
  grep -q '"event":"env.gc.completed"' "$LOG_SRV_EGC" && break
done
grep -q '"event":"env.gc.completed"' "$LOG_SRV_EGC" \
  || fail "live-env-gc не дошёл до completed за 180с (медленный shell 25с не доехал — per-request бюджет не работает?)"
# пин факта медленной команды (Low-5 ревью кода): от старта фазы до
# completed прошло ≥ задержки — откажи MOCK_CMD_DELAY_MS молча, ассерт
# ловит исчезновение покрытия per-request таймаута
T14B_END=$(date +%s)
ELAPSED_14B=$((T14B_END - T14B_START))
[ "$ELAPSED_14B" -ge 24 ] \
  || fail "14b отработала за ${ELAPSED_14B}с < 25с задержки shell — MOCK_CMD_DELAY_MS не применился, покрытие per-request таймаута исчезло"
CMDS=$(grep -c '"event":"mock.shell"' "$LOG_MOCK")
[ "$CMDS" = "1" ] || fail "shell-вызовов task-env-gc.sh за проход: $CMDS, ждём ровно один (батч #1526)"
grep -q '"event":"env.swept"' "$LOG_SRV_EGC" \
  || fail "live-env-gc не получил вердикт SWEPT"
# свежая строка (2061) не кандидат; оба старых кандидата снесены одной
# командой: счётчики completed сходятся
COMPLETED=$(grep '"event":"env.gc.completed"' "$LOG_SRV_EGC" | tail -1)
echo "$COMPLETED" | grep -q '"swept":2' || fail "completed без swept=2 (батч не собран): $COMPLETED"
echo "$COMPLETED" | grep -q '"candidates":2' \
  || fail "completed насчитал не двух кандидатов: $COMPLETED"
echo "$COMPLETED" | grep -q '"batch":2' \
  || fail "completed не несёт факт батча: $COMPLETED"
grep -q '"event":"mock.session_deleted"' "$LOG_MOCK" \
  || fail "bootstrap env-gc не погашен после прохода"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 14 ок: observe без мутаций, live снёс двух кандидатов ОДНИМ shell-вызовом (батч #1526), свежая не тронута, bootstrap погашен"

# 14c: реальный скрипт сноса на фикстуре — shell-граница под автотестом
# (мок 14b эмулирует исход shell; гарды и грамматика самого
# task-env-gc.sh до этого проверялись только ручными смоуками)
say "фаза 14c: реальный task-env-gc.sh — SWEPT/UNTRACKED/DIRTY/FAIL(status)/FOREIGN/NOREPO/ABSENT, идемпотентность"
GC_FIX="$RUN_DIR/envgc-fixture"
GC_SCRIPT="$PWD/ops/task-env-gc.sh"
mkdir -p "$GC_FIX/checkout"
git -C "$GC_FIX/checkout" init -q
git -C "$GC_FIX/checkout" -c user.email=e2e@stand -c user.name=e2e commit --allow-empty -q -m init
echo tracked > "$GC_FIX/checkout/tracked.txt"
git -C "$GC_FIX/checkout" add tracked.txt
git -C "$GC_FIX/checkout" -c user.email=e2e@stand -c user.name=e2e commit -qm tracked
gc_sweep() { ( cd "$GC_FIX/checkout" && UWUWU_ENV_ROOT="$GC_FIX/envs" bash "$GC_SCRIPT" sweep "$1" ); }
# clean: ворктри зарегистрирован в чекауте-фикстуре, porcelain пуст → SWEPT
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990001 "$GC_FIX/envs/990001/repo"
V=$(gc_sweep 990001); [ "$V" = "ENV-GC 990001 SWEPT" ] || fail "clean-фикстура не SWEPT: $V"
[ -d "$GC_FIX/envs/990001" ] && fail "clean-фикстура пережила снос"
git -C "$GC_FIX/checkout" worktree list --porcelain | grep -q 990001 && fail "worktree чистой фикстуры не снят"
git -C "$GC_FIX/checkout" branch --list work/task-990001 | grep -q . && fail "ветка чистой фикстуры не удалена"
V=$(gc_sweep 990001); [ "$V" = "ENV-GC 990001 ABSENT" ] || fail "повторный снос не ABSENT: $V"
# untracked-only (#2359 NFT-3): только «??» → UNTRACKED со сносом
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990002 "$GC_FIX/envs/990002/repo"
echo dirt > "$GC_FIX/envs/990002/repo/dirty.txt"
V=$(gc_sweep 990002); [ "$V" = "ENV-GC 990002 UNTRACKED" ] || fail "untracked-фикстура не UNTRACKED: $V"
[ -d "$GC_FIX/envs/990002" ] && fail "untracked-env пережил снос"
# tracked dirty: модификация закоммиченного файла → DIRTY, env жив
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990006 "$GC_FIX/envs/990006/repo"
echo edited >> "$GC_FIX/envs/990006/repo/tracked.txt"
V=$(gc_sweep 990006); [ "$V" = "ENV-GC 990006 DIRTY" ] || fail "трекнутая фикстура не DIRTY: $V"
[ -d "$GC_FIX/envs/990006" ] || fail "DIRTY-env снесён молча"
# mixed (#2359, пин тестера): трекнутая грязь + untracked в одном env →
# DIRTY, env жив: наличие «??» не перебивает трекнутую классификацию
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990020 "$GC_FIX/envs/990020/repo"
echo edited >> "$GC_FIX/envs/990020/repo/tracked.txt"
echo dirt > "$GC_FIX/envs/990020/repo/dirty.txt"
V=$(gc_sweep 990020); [ "$V" = "ENV-GC 990020 DIRTY" ] || fail "mixed-фикстура не DIRTY: $V"
[ -d "$GC_FIX/envs/990020" ] || fail "mixed-env снесён молча"
# foreign: repo/.git без регистрации в чекауте → FOREIGN, env жив
mkdir -p "$GC_FIX/envs/990003/repo"; git -C "$GC_FIX/envs/990003/repo" init -q
V=$(gc_sweep 990003); [ "$V" = "ENV-GC 990003 FOREIGN" ] || fail "чужой env не FOREIGN: $V"
[ -d "$GC_FIX/envs/990003" ] || fail "чужой env снесён"
# norepo: env без repo/.git → NOREPO, env жив
mkdir -p "$GC_FIX/envs/990004/repo"; echo '{"x":1}' > "$GC_FIX/envs/990004/repo/data.json"
V=$(gc_sweep 990004); [ "$V" = "ENV-GC 990004 NOREPO" ] || fail "env без repo не NOREPO: $V"
[ -d "$GC_FIX/envs/990004" ] || fail "norepo-env снесён"
# absent: каталога нет → ABSENT
V=$(gc_sweep 990005); [ "$V" = "ENV-GC 990005 ABSENT" ] || fail "отсутствующий env не ABSENT: $V"
# батч-вызов (#1526): одна команда со списком строк — все вердикт-строки
# одного вызова; per-row форма (выше) жива для совместимости окон выкатки
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990011 "$GC_FIX/envs/990011/repo"
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990012 "$GC_FIX/envs/990012/repo"
echo dirt > "$GC_FIX/envs/990012/repo/dirty.txt"
mkdir -p "$GC_FIX/envs/990013/repo"; git -C "$GC_FIX/envs/990013/repo" init -q
mkdir -p "$GC_FIX/envs/990014/repo"; echo '{"x":1}' > "$GC_FIX/envs/990014/repo/data.json"
GC_BATCH=$( ( cd "$GC_FIX/checkout" && UWUWU_ENV_ROOT="$GC_FIX/envs" bash "$GC_SCRIPT" sweep 990011 990012 990013 990014 990015 ) )
EXPECTED_BATCH="ENV-GC 990011 SWEPT
ENV-GC 990012 UNTRACKED
ENV-GC 990013 FOREIGN
ENV-GC 990014 NOREPO
ENV-GC 990015 ABSENT"
[ "$GC_BATCH" = "$EXPECTED_BATCH" ] || fail "батч-вызов вернул не полный набор вердиктов: «$GC_BATCH»"
# FAIL-продолжение: заблокированный ворктри — worktree remove отказывает
# (FAIL-вердикт строки), вердикты остальных строк батча доезжают
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990016 "$GC_FIX/envs/990016/repo"
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990017 "$GC_FIX/envs/990017/repo"
git -C "$GC_FIX/checkout" worktree lock "$GC_FIX/envs/990016/repo"
GC_FAIL_BATCH=$( ( cd "$GC_FIX/checkout" && UWUWU_ENV_ROOT="$GC_FIX/envs" bash "$GC_SCRIPT" sweep 990016 990017 ) )
echo "$GC_FAIL_BATCH" | grep -q '^ENV-GC 990016 FAIL (worktree remove)$' \
  || fail "заблокированный ворктри не FAIL: «$GC_FAIL_BATCH»"
echo "$GC_FAIL_BATCH" | grep -q '^ENV-GC 990017 SWEPT$' \
  || fail "цикл не продолжился после FAIL строки: «$GC_FAIL_BATCH»"
[ -d "$GC_FIX/envs/990017" ] && fail "последняя строка батча 990017 не снесена — FAIL соседа прервал цикл"
# внезапный abort строки: инъекция явного return ≠ 0 в копии скрипта —
# по контракту per-row функции страховка цикла ловит только не-ноль
# статуса функции (|| гасит set -e внутри тела — см. хедер скрипта)
GC_ABORT_COPY="$RUN_DIR/task-env-gc-abort-inject.sh"
ABORT_ROW=990018
GC_INJECT="s/^sweep_one() {\$/sweep_one() { [ \"\$1\" = \"$ABORT_ROW\" ] \&\& return 7;/"
sed "$GC_INJECT" "$GC_SCRIPT" > "$GC_ABORT_COPY"
grep -q 'return 7' "$GC_ABORT_COPY" || fail "инъекция abort не легла в копию скрипта (пин структуры: sweep_one() { на отдельной строке)"
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990018 "$GC_FIX/envs/990018/repo"
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990019 "$GC_FIX/envs/990019/repo"
GC_ABORT=$( ( cd "$GC_FIX/checkout" && UWUWU_ENV_ROOT="$GC_FIX/envs" bash "$GC_ABORT_COPY" sweep 990018 990019 ) )
echo "$GC_ABORT" | grep -q '^ENV-GC 990018 FAIL' || fail "abort-строка не изолирована FAIL: «$GC_ABORT»"
echo "$GC_ABORT" | grep -q '^ENV-GC 990019 SWEPT$' || fail "после abort строки цикл потерял остальные: «$GC_ABORT»"
# битый индекс (#2359): status неуспешен → FAIL(status) без мутаций.
# Индекс общий у ворктри фикстуры — порча последней фикстурой фазы.
git -C "$GC_FIX/checkout" worktree add -q -b work/task-990007 "$GC_FIX/envs/990007/repo"
GC_BAD_IDX=$(git -C "$GC_FIX/envs/990007/repo" rev-parse --git-path index)
echo garbage > "$GC_BAD_IDX"
V=$(gc_sweep 990007); [ "$V" = "ENV-GC 990007 FAIL (status)" ] || fail "битый индекс не FAIL(status): $V"
[ -d "$GC_FIX/envs/990007" ] || fail "env с битым индексом снесён (мутация без знания чистоты)"
say "14c ок: реальный скрипт вернул все вердикты, батч-вызов полный, FAIL/abort строки изолированы, повтор ABSENT"

say "фаза 16: мастер-сессия тестера (#1607); волна аналитика снесена (#3250)"
# Свой стек: свежий мок (test:hold — тестер отрабатывает ход, но строку
# не двигает: повторный вход управляется стендом детерминированно),
# свежий state. Тестер: Testing → In Progress → Testing — один спавн,
# вход доставляет re-entry wake в ту же сессию.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_1607="$RUN_DIR/server-1607.log"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  MOCK_VERDICTS="test:hold;dev:hold" \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2060:Testing" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_1607" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
# ждём спавн тестера (2 тика+)
SEEN=0
while [ $SEEN -lt 24 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"spawn.done","number":2060,"slot":"Test"' "$LOG_SRV_1607" 2>/dev/null && break
done
grep -q '"event":"spawn.done","number":2060,"slot":"Test"' "$LOG_SRV_1607" \
  || fail "тестер 2060 не заспавнен (spawn.done Test нет)"
# повторный вход тестера ведёт стенд: Testing → In Progress → Testing
mcp task_edit '{"number":2060,"project":"uwuwu","status":"In Progress"}' | grep -q '"isError":false' \
  || fail "task_edit 2060 → In Progress не применился"
sleep 12  # тик: переход сохраняет живую ячейку, взводит маркер
mcp task_edit '{"number":2060,"project":"uwuwu","status":"Testing"}' | grep -q '"isError":false' \
  || fail "task_edit 2060 → Testing не применился"
SEEN=0
while [ $SEEN -lt 24 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"wakeup.tester_reentry_delivered"' "$LOG_SRV_1607" 2>/dev/null && break
done
grep -q '"event":"wakeup.tester_reentry_delivered"' "$LOG_SRV_1607" \
  || fail "re-entry wake тестера не доставлен"
TEST_SPAWNS=$(grep -c '"event":"spawn.done","number":2060,"slot":"Test"' "$LOG_SRV_1607" || true)
[ "$TEST_SPAWNS" -eq 1 ] || fail "мастер-сессия тестера не едина (спавнов Test: $TEST_SPAWNS, ожидается 1)"
TEST_SESS=$(grep -o '"event":"spawn.done","number":2060,"slot":"Test"[^}]*' "$LOG_SRV_1607" | head -1 | grep -o '"session":"[^"]*"' | head -1 | sed 's/"session":"//;s/"//' || true)
REENTRY_SESS=$(grep -o '"event":"wakeup.tester_reentry_delivered"[^}]*' "$LOG_SRV_1607" | head -1 | grep -o '"session":"[^"]*"' | head -1 | sed 's/"session":"//;s/"//' || true)
[ -n "$TEST_SESS" ] && [ "$TEST_SESS" = "$REENTRY_SESS" ] \
  || fail "re-entry ушёл не в ту сессию (spawn: $TEST_SESS, re-entry: $REENTRY_SESS)"
grep '"event":"mock.session_compacted"' "$LOG_MOCK" 2>/dev/null | grep -q "\"id\":\"$TEST_SESS\"" \
  && fail "тестер $TEST_SESS попал под компакт (мастер-тестер компактит только нативный порог, не проход)"
say "16a ок: тестер 2060 — один спавн, re-entry wake в ту же сессию ($TEST_SESS), без компакта"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 16 ок: мастер-тестер (1 спавн + re-entry wake)"

say "фаза 16f: мастер-пара fast-строк — батч одним PR (uwuwu#3258)"
# Свой стек: конфиг с секцией [fast_pair], две fast-строки в In Progress без
# claim. Ожидание: батч открыт (anchor — меньший номер), одна сессия
# девелопера (перенесена в env батча), дев ведёт обе в Result review и
# ставит PR; ревьювер просыпается один раз на батч, обе строки в Review;
# финиш возвращается девелоперу: он мержит PR (моком не ходит) и оставляет
# строки в Review владельца (uwuwu#3398, #3459), демон automerge строки
# пары не мержит.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
CONFIG_FP="$RUN_DIR/config.memory.fp.toml"
cp "$CONFIG" "$CONFIG_FP"
printf '\n[fast_pair]\nprojects = ["uwuwu"]\n' >> "$CONFIG_FP"
LOG_SRV_FP="$RUN_DIR/server-fastpair.log"
MOCK_MODE=agent MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG_FP UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2070:In Progress:classes=ft;2071:In Progress:classes=ft" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_FP" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
SEEN=0
while [ $SEEN -lt 24 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"fast_pair.review_prompt_delivered"' "$LOG_SRV_FP" 2>/dev/null && break
done
grep -q '"event":"fast_pair.batch_opened"' "$LOG_SRV_FP" \
  || fail "батч мастер-пары не открыт (fast_pair.batch_opened нет)"
grep -q '"event":"fast_pair.dev_prompt_delivered"' "$LOG_SRV_FP" \
  || fail "промпт батча девелоперу не доставлен (fast_pair.dev_prompt_delivered нет)"
grep -q '"event":"fast_pair.review_prompt_delivered"' "$LOG_SRV_FP" \
  || fail "промпт ревью батча не доставлен (fast_pair.review_prompt_delivered нет)"
# раунд ревью отработан (вердикт approve на обе строки) → финиш-промпт
# девелоперу, он помечает строки automerge off: батч закрыт, строки в Review
SEEN=0
while [ $SEEN -lt 12 ]; do
  SEEN=$((SEEN + 1))
  sleep 5
  grep -q '"event":"fast_pair.finish_prompt_delivered"' "$LOG_SRV_FP" 2>/dev/null \
    && python3 -c "import json,sys; st=json.load(open(sys.argv[1])); sys.exit(0 if not (st.get('fast_pair') or {}).get('uwuwu') else 1)" "$STATE" 2>/dev/null \
    && break
done
grep -q '"event":"fast_pair.finish_prompt_delivered"' "$LOG_SRV_FP" \
  || fail "финиш-промпт девелоперу не доставлен (fast_pair.finish_prompt_delivered нет)"
[ "$(grep -c '"event":"fast_pair.session_created"' "$LOG_SRV_FP")" = "2" ] \
  || fail "сессий пары не две (девелопер + ревьювер)"
grep -q '"event":"spawn.done"' "$LOG_SRV_FP" \
  && fail "построчный спавн по fast-строкам пошёл мимо пары (spawn.done есть)"
# uwuwu#3425: сессия девелопера живёт в стабильном каталоге проекта и в env
# батча НЕ переезжает (промпт называет env абсолютным путём) — переноса нет.
[ "$(grep -c '"event":"mock.session_moved"' "$LOG_MOCK" 2>/dev/null)" = "0" ] \
  || fail "девелопер пары перенесён вопреки #3425 (mock.session_moved есть)"
python3 - "$STATE" <<'PY' || fail "батч мастер-пары не закрыт после финиша девелопера"
import json, sys
st = json.load(open(sys.argv[1]))
b = (st.get("fast_pair") or {}).get("uwuwu")
assert not b, f"батч uwuwu не закрыт: {b}"
print("[e2e] батч пары закрыт: строки в Review владельца (#3459)")
PY
for n in 2070 2071; do
  [ "$(task_status $n)" = "Review" ] \
    || fail "строка $n не в Review после финиша пары (должна висеть у владельца, #3459)"
  # ячейки строк батча: одна ветка anchor на обеих, один PR от девелопера
  mcp task_get "{\"number\":$n,\"project\":\"uwuwu\"}" | grep -q "work/task-2070" \
    || fail "ячейка Branch строки $n не на ветке батча work/task-2070"
  mcp task_get "{\"number\":$n,\"project\":\"uwuwu\"}" | grep -q "pull/1" \
    || fail "ячейка PR строки $n пуста или не PR батча"
done
# ревьювер: компакт перед промптом, сессия осталась в мастер-чекауте
grep -q '"event":"mock.session_compacted"' "$LOG_MOCK" 2>/dev/null \
  || fail "компакт ревьювера перед промптом не выполнен (mock.session_compacted)"
grep -q 'agents-env/2070/repo' "$LOG_MOCK" \
  || fail "промпт батча не называет env абсолютным путём (uwuwu#3425)"
say "16f ок: батч 2070+2071 — дев → Result review, ревью один раз, финиш девелопером, обе строки в Review владельца"

say "фаза 17: ответ владельца через агента снимает Needs attention (#1607/#1619)"
# Свой стек: строка ушла в Needs attention из Design по вопросу агента,
# ответ владельца пришёл в чат (моделируется аргументом owner_answer).
# Без ответа ребро закрыто, с ответом — возврат в стадию-источник.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_1619="$RUN_DIR/server-1619.log"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2063:Design" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_1619" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 5
mcp task_get '{"number":2063}' | grep -q '"isError":false' \
  || fail "сид 2063 не прочитан (фаза 17)"
mcp task_edit '{"number":2063,"project":"uwuwu","status":"Needs attention"}' | grep -q '"isError":false' \
  || fail "Design → Needs attention не применился (фаза 17)"
NEG=$(mcp task_edit '{"number":2063,"project":"uwuwu","status":"Design"}')
printf '%s' "$NEG" | grep -q '"isError":true' \
  || fail "снятие без ответа не отклонено (фаза 17)"
printf '%s' "$NEG" | grep -q 'owner_answer' \
  || fail "отказ не называет ключ owner_answer (фаза 17)"
NEG_EMPTY=$(mcp task_edit '{"number":2063,"project":"uwuwu","status":"Design","owner_answer":"   "}')
printf '%s' "$NEG_EMPTY" | grep -q '"isError":true' \
  || fail "пробельный ответ принят как факт (фаза 17)"
[ "$(task_status 2063 2>/dev/null || true)" = "Needs attention" ] \
  || fail "отказ изменил статус строки (фаза 17)"
mcp task_edit '{"number":2063,"project":"uwuwu","status":"Design","owner_answer":"владелец: делай как в чате"}' | grep -q '"isError":false' \
  || fail "возврат с ответом владельца отклонён (фаза 17)"
# Доказательство — и событие гарда, и ФАКТИЧЕСКИЙ статус носителя: событие
# одно фиксирует решение гарда, но не запись. Без второй проверки фаза
# проходила зелёной, хотя мок-носитель молча игнорировал новое ребро и
# task_get продолжал показывать Needs attention (#1619, найдено тестером).
grep -q '"event":"board.status_transition","number":2063,"from":"Needs attention","to":"Design"' "$LOG_SRV_1619" \
  || fail "гард не зафиксировал возврат Needs attention → Design (фаза 17)"
[ "$(task_status 2063 2>/dev/null || true)" = "Design" ] \
  || fail "гард пропустил ребро, но носитель не записал Design (фаза 17)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 17 ок: NA → Design с owner_answer без ручного флипа; без ответа и с пробелами — отказ"

# фаза 18 (#1837): счётчик раундов различает вердикт. Канал — структурированный
# ключ verdict на task_edit: Low-only approve на счётной паре сбрасывает серию
# (парковки нет), request_changes — инкремент; статусная запись без вердикта
# стирает отложенный вердикт (окно A→B→A закрыто на стороне записи).
# Наблюдаемое — review_rounds/review_verdicts в state-файле после тика.
state_int() { # $1 — state-файл, $2 — python-выражение над корнем json;
  # сбой чтения (нет файла/python/битый json) не схлопывается в число —
  # текст отказа называет реальную причину, а не винит счётчик
  python3 - "$1" "$2" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    print(eval(sys.argv[2], {"d": d}))
except Exception as e:
    print(f"STATE_READ_FAILED: {type(e).__name__}: {e}")
PY
}
wait_new_tick() { # $1 — лог сервера: ждём tick.completed новее счётчика
  local before after
  before=$(grep -c '"event":"tick.completed"' "$1" 2>/dev/null || true)
  for _ in $(seq 1 12); do
    sleep 5
    after=$(grep -c '"event":"tick.completed"' "$1" 2>/dev/null || true)
    [ "$after" -gt "$before" ] && return 0
  done
  return 1
}
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_1837="$RUN_DIR/server-1837.log"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2064:Result review" \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_1837" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE"
sleep 5
mcp task_get '{"number":2064}' | grep -q '"isError":false' \
  || fail "сид 2064 не прочитан (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "первый тик не пришёл (фаза 18)"
NEG_PAIR=$(mcp task_edit '{"number":2064,"project":"uwuwu","verdict":"approve"}')
printf '%s' "$NEG_PAIR" | grep -q '"isError":true' \
  || fail "verdict без status принят (фаза 18)"
NEG_SET=$(mcp task_edit '{"number":2064,"project":"uwuwu","status":"In Progress","verdict":"hold"}')
printf '%s' "$NEG_SET" | grep -q '"isError":true' \
  || fail "неизвестное значение verdict принято (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"In Progress","verdict":"approve"}' | grep -q '"isError":false' \
  || fail "переход с verdict: approve отклонён (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "тик после approve не пришёл (фаза 18)"
[ "$(state_int "$STATE" "sum(d.get('review_rounds', {}).values())")" = "0" ] \
  || fail "approve посчитан в счётчик — ложный кап воспроизвёлся (фаза 18)"
[ "$(state_int "$STATE" "len(d.get('review_verdicts', {}))")" = "0" ] \
  || fail "тик не потребил отложенный вердикт (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"Result review"}' | grep -q '"isError":false' \
  || fail "возврат дева в Result review отклонён (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "тик после возврата не пришёл (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"In Progress","verdict":"request_changes"}' | grep -q '"isError":false' \
  || fail "request_changes-переход отклонён (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "тик после request_changes не пришёл (фаза 18)"
[ "$(state_int "$STATE" "sum(d.get('review_rounds', {}).values())")" = "1" ] \
  || fail "request_changes не посчитан — калибровка капа сломана (фаза 18)"
# окно A→B→A: stale approve стирается статусной записью без вердикта —
# следующий ход без вердикта (владелец/фабрика) считается как раньше
mcp task_edit '{"number":2064,"project":"uwuwu","status":"Result review","verdict":"approve"}' | grep -q '"isError":false' \
  || fail "approve-вердикт на возврате отклонён (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"In Progress"}' | grep -q '"isError":false' \
  || fail "ход без вердикта отклонён (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"Result review"}' | grep -q '"isError":false' \
  || fail "второй возврат дева отклонён (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "тик после второго возврата не пришёл (фаза 18)"
mcp task_edit '{"number":2064,"project":"uwuwu","status":"In Progress"}' | grep -q '"isError":false' \
  || fail "ход владельца без вердикта отклонён (фаза 18)"
wait_new_tick "$LOG_SRV_1837" || fail "тик после хода владельца не пришёл (фаза 18)"
[ "$(state_int "$STATE" "sum(d.get('review_rounds', {}).values())")" = "2" ] \
  || fail "stale approve маскировал счёт: ожидался раунд 2 (фаза 18)"
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
say "фаза 18 ок: approve не двигает счётчик, request_changes — инкремент, stale-вердикт стирается записью без вердикта"

# фаза 19 (#1884): кап ревью-раундов на живом тике и модель вне контура.
# Шесть подряд request_changes считаются и назначают следующий раунд;
# седьмой паркует строку в Needs attention с дайджестом, без восьмого
# раунда и без вызова модели. GEMINI_API_KEY в окружении — регресс-проба:
# сервер стартует от исходного CONFIG и работает механически, модельный
# контур не оживает. Легаси-секцию [judge] в конфиг больше не дописываем:
# корень Config под deny_unknown_fields (#2475) — такой конфиг сервер
# отказывает на старте с именем поля; класс отказа пинит unit-тест
# legacy_executor_section_refuses_start_naming_the_field
# (config_startup_contract.rs). Здесь остаётся живой тик капа 7.
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
sleep 1
rm -f "$STATE"
LOG_SRV_1884="$RUN_DIR/server-1884.log"
MOCK_MODE=plain MOCK_PORT=$PORT_MOCK MOCK_MCP_URL="http://127.0.0.1:$PORT_SRV" \
  MOCK_MCP_TOKEN_FILE="$TOKEN_FILE" MOCK_STEP_MS=300 \
  "$BIN_MOCK" >"$LOG_MOCK" 2>&1 &
MOCK_PID=$!
sleep 1
UWUWU_SERVER_CONFIG=$CONFIG UWUWU_HUB_DRIVER=memory UWUWU_SERVER_STATE=$STATE PORT=$PORT_SRV \
  UWUWU_SERVER_MODE=live UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  UWUWU_MOCK_SEED="2065:Result review" GEMINI_API_KEY=stand-unused-judge-key \
  RUST_LOG=info "$BIN_SRV" >"$LOG_SRV_1884" 2>&1 &
SRV_PID=$!
stand_fetch_oauth_token "$PORT_SRV" mockpass "$TOKEN_FILE" \
  || fail "фаза 19: сервер не поднялся (health)"
wait_srv || fail "сервер 19-й фазы не поднялся (health тишина)"
grep -q '"event":"http.listening"' "$LOG_SRV_1884" \
  || fail "сервер не стартовал (фаза 19)"
mcp task_get '{"number":2065}' | grep -q '"isError":false' \
  || fail "сид 2065 не прочитан (фаза 19)"
wait_new_tick "$LOG_SRV_1884" || fail "первый тик не пришёл (фаза 19)"

for round in $(seq 1 7); do
  # База спавнов — перед седьмым rc: раньше в контуре легально спавнятся
  # ревьюер и дев, сравнение с их числом дало бы ложный «восьмой раунд».
  if [ "$round" -eq 7 ]; then
    SPAWNS_BEFORE=$(grep -c '"event":"spawn.done","number":2065' "$LOG_SRV_1884" || true)
  fi
  mcp task_edit '{"number":2065,"project":"uwuwu","status":"In Progress","verdict":"request_changes"}' \
    | grep -q '"isError":false' || fail "rc-переход $round отклонён (фаза 19)"
  wait_new_tick "$LOG_SRV_1884" || fail "тик после rc $round не пришёл (фаза 19)"
  if [ "$round" -lt 7 ]; then
    [ "$(state_int "$STATE" "sum(d.get('review_rounds', {}).values())")" = "$round" ] \
      || fail "счётчик после rc $round ≠ $round (фаза 19)"
    mcp task_edit '{"number":2065,"project":"uwuwu","status":"Result review"}' \
      | grep -q '"isError":false' || fail "возврат в ревью $round отклонён (фаза 19)"
    wait_new_tick "$LOG_SRV_1884" || fail "тик после возврата $round не пришёл (фаза 19)"
  fi
done
[ "$(task_status 2065 2>/dev/null || true)" = "Needs attention" ] \
  || fail "7-й rc не запарковал строку (фаза 19)"
grep -q '"event":"review.rounds_escalated","number":2065,"rounds":7,"cap":7' "$LOG_SRV_1884" \
  || fail "нет события капа 7 (фаза 19)"
mcp task_get '{"number":2065}' | grep -q 'Review-round cap' \
  || fail "дайджест капа не posted (фаза 19)"
[ "$(state_int "$STATE" "sum(d.get('review_rounds', {}).values())")" = "0" ] \
  || fail "счётчик не сброшен после паркинга (фаза 19)"
[ "$(grep -c '"event":"spawn.done","number":2065' "$LOG_SRV_1884" || true)" = "$SPAWNS_BEFORE" ] \
  || fail "после капа назначен восьмой раунд (фаза 19)"
if grep -Eqi 'judge|GEMINI' "$LOG_SRV_1884"; then
  fail "модельный контур активировался по GEMINI_API_KEY (фаза 19)"
fi
kill "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
wait "$SRV_PID" "$MOCK_PID" 2>/dev/null || true
SRV_PID=""; MOCK_PID=""
say "фаза 19 ок: 6 раундов считаются, 7-й паркует с дайджестом без 8-го раунда; GEMINI_API_KEY не оживляет модельный контур"

say "ИТОГ: E2E зелёный (observe-чистота + полный цикл с ре-энтри и семейство-непрерывностью сессий #1237 + мульти-экзекьютор + гард #1163 + self-эхо в прод-геометрии #1237 + слепой hold #1263 + преемпшен CUP #1259 + давка-волна #1412 + дример #1306 + phantom-квитанции #1331 + lost-сессия #1288: десинк-парковка + lost-resurrection + env-gc #1431 + мастер-сессии и компакт #1607 + ответ владельца из NA #1619 + вердикт-канал счётчика #1837 + кап 7 и модель вне контура #1884); логи: $RUN_DIR"

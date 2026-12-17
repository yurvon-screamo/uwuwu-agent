#!/usr/bin/env bash
# stand_tests.sh — тест-сьют порт-контракта стендов (#1304).
#
# Что пинит (поведение, не строки):
#   1. stand_pick_ports: N различных свободных портов; отказ без python3 —
#      ненулевой RC; вызов без аргумента — громкий отказ.
#   2. Каждый стенд-скрипт при отказе подбора умирает на присваивании —
#      до cargo build и до старта процессов. Ассерт — наблюдаемая точка
#      смерти: rc≠0 + отказ python3 в stderr + say-прогресса в stdout нет
#      (подбор идёт до первой say-строки каждого скрипта). Shim несёт утилиты
#      шапки (dirname/mktemp/mkdir/sed/date) без python3; bash — абсолютным
#      путём (env резолвит «bash» по НОВОМУ PATH — иначе скрипт не стартует
#      и проба вырождается в вечный rc=127). Регресс «статус подбора
#      проглочен» (read <<<"$(…)") и снос вызова подбора красят пробу:
#      первый — say печатается, второй — python3 в stderr не появляется.
#   3. mock.started строго после успешного бинда с фактическим портом:
#      занятый порт → RC≠0 и «started» в логе НЕТ (маскировка «up + паника»
#      не вернулась); свободный → строка есть, requested_port == port.
#   4. Порт-блок e2e.sh на контракте портов, не на деривации (#1304):
#      дефолтный путь порт-блока даёт 3 различных порта (сервер, мок,
#      мок-2), переменные живут независимыми присваиваниями; оверрайды
#      уважаются как есть.
#      Структурный пин 4c: арифметики в извлечённом порт-блоке нет —
#      по контракту порт — оверрайд или подбор, никаких вычислений;
#      любая деривация красит по построению.
#   5. Срез секций стенда: allow-list validate_runtime без секций
#      активации (#1822), у скриптов стендов нет локальных копий среза.
#   6. Самотест гарда матрицы стендов (#2391): реплика-layout с копией
#      настоящего check_stand_matrix.sh — дубль stem, tier вне
#      smoke/full, лишнее поле строки, отсутствующий файл матрицы,
#      отсутствующий и призрачный stem обязаны краснеть.
#   7. Запас тика фазы 5 (#2155): MOCK_STEP_MS блока фазы 5 минус poll_sec
#      из ops/config.memory.toml не меньше 5 с. Якорь — границы блока
#      (say «фаза 5:» … «фаза 5 ок»), не проза комментария.
#   8. Boundary-смоук старта (#2485): сервер стартует в observe с четырьмя
#      рецептами (срез живого config.toml хелпером stand_config.sh + копии
#      committed memory/multi/mock) и отвечает /health за 30 с; бинарь —
#      безусловная сборка, иначе смоук слеп к новому полю валидации.
#      Плюс структурный трипваер oauth/driver по скриптам стендов и
#      триггер-пин: shipped case-блок changes-джобы ci.yml исполняется
#      как есть на путях конфига — доставка смоука на PR не разъезжается
#      с ci.yml молча.
#   9. Фаза 19 e2e.sh (#2601): снятые секции конфига в конфиг стенда не
#      дописываются ни в одной форме (heredoc-голый заголовок строки,
#      заголовок в кавычках на строке с редиректом/printf/echo/cat).
#      Блок фазы (якорь — её собственные границы) без производного
#      CONFIG_1884; старт — от исходного CONFIG под fail-обёрткой health
#      (проба с допуском пробелов/кавычек). Дописки снятых секций нет
#      ни в одном стенд-скрипте; проза комментариев детектор не красит.
#   10. Единый источник моделей стендов (#2629): прод-литералы
#      (opencode-go/, zai-coding-plan/ и голые "opencode-go"/"zai-coding-plan")
#      запрещены в ожиданиях analyst-/
#      квотного стендов (файл целиком, не-комментарные строки) и в блоке
#      фазы 16 e2e.sh; литерал фазы 16 сверяется с common-константой
#      фикстуры usecase. Shell Rust-константы импортировать не может —
#      равенство держит гард. Пустое извлечение = FAIL с именем якоря.
#      Самотест репликами (§6) обязателен: зелёная реплика проходит,
#      прод-литерал и рассинхрон краснеют.
#
# Запуск: bash server/ops/stand/tests/stand_tests.sh   (cargo build мока и
# сервера сам: мок — по отсутствию, сервер в разделе 8 — безусловно)
# Выход: 0 — провалов нет (скипы с причиной возможны: счётчик SKIP в
# сводке); 1 — есть провалы (список в stdout).
# Шим — врапперы абсолютными путями; санати-проба шима идёт до секций.
# Секция 3 без python3 в окружении сьюта — SKIP с причиной, не FAIL (#2511).
set -uo pipefail

STAND_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SERVER_DIR="$STAND_DIR/../.."
SCRIPTS=(e2e.sh e2e_crons.sh e2e_peak.sh e2e_cup.sh e2e_tester_fail.sh)

PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); echo "ok: $1"; }
bad()  { FAIL=$((FAIL+1)); echo "FAIL: $1"; }
skip() { SKIP=$((SKIP+1)); echo "SKIP: $1 — $2"; }
finish() {
  echo "----"
  echo "итог: $PASS ok, $FAIL FAIL, $SKIP SKIP"
  [ "$FAIL" -eq 0 ]
}

# Детект Windows-оболочки (#2511): MSYS/MINGW/CYGWIN меняют семантику
# бинарей (копии вместо линков, суффикс .exe) — пробы ниже либо работают
# через врапперы/суффикс, либо скипаются с причиной в строке SKIP.
OS_UNAME="$(uname -s 2>/dev/null || echo unknown)"
case "$OS_UNAME" in
  MSYS*|MINGW*|CYGWIN*) BIN_SUFFIX=".exe" ;;
  *) BIN_SUFFIX="" ;;
esac

# PATH-шим: утилиты, которые скрипты зовут в шапке до подбора и между
# подбором и первой say-строкой; python3 НЕТ — единственная точка отказа
# здорового скрипта: присваивание ports="$(stand_pick_ports …)" под set -e
SHIM="$(mktemp -d)"
OUT_DIR="$(mktemp -d)"
trap 'rm -rf "$SHIM" "$OUT_DIR"' EXIT
# Врапперы абсолютными путями вместо ln -s (#2511): в MSYS Git Bash
# ln -s вне дерева MSYS делает копию бинаря — копия не стартует без
# msys-2.0.dll (exit 127) при урезанном PATH. Враппер-скрипт зовёт
# настоящий бинарь по абсолютному пути (пути — в одинарных кавычках,
# пробелы в Windows-путях не рвут команду). Единый механизм на обеих
# платформах: Linux CI упражняет те же врапперы.
BASH_BIN="$(command -v bash)"
for util in dirname mktemp mkdir sed date; do
  util_bin="$(command -v "$util")"
  {
    printf '#!%s\n' "$BASH_BIN"
    printf "exec '%s' \"\$@\"\n" "$util_bin"
  } > "$SHIM/$util"
  chmod +x "$SHIM/$util"
done

# Санити-проба шима до секций (#2511): каждая утилита враппера обязана
# стартовать при PATH=шим и дать осмысленный вывод; отказ — громкий bad
# с именем утилиты здесь, а не downstream-смерть проб (cd: null directory).
shim_probe_dir=""
shim_ok=1
[ "$(PATH="$SHIM" dirname /a/b 2>/dev/null)" = "/a" ] || { shim_ok=0; shim_bad_util="dirname"; }
if [ "$shim_ok" = 1 ]; then
  shim_probe_dir="$(PATH="$SHIM" mktemp -d 2>/dev/null)" && [ -d "$shim_probe_dir" ] \
    || { shim_ok=0; shim_bad_util="mktemp"; }
fi
if [ "$shim_ok" = 1 ]; then
  PATH="$SHIM" mkdir -p "$SHIM/.probe" 2>/dev/null && [ -d "$SHIM/.probe" ] \
    || { shim_ok=0; shim_bad_util="mkdir"; }
  rmdir "$SHIM/.probe" 2>/dev/null
fi
if [ "$shim_ok" = 1 ]; then
  [ "$(printf 'a\n' | PATH="$SHIM" sed 's/a/b/' 2>/dev/null)" = "b" ] \
    || { shim_ok=0; shim_bad_util="sed"; }
fi
if [ "$shim_ok" = 1 ]; then
  [[ "$(PATH="$SHIM" date +%s 2>/dev/null)" =~ ^[0-9]+$ ]] \
    || { shim_ok=0; shim_bad_util="date"; }
fi
[ -n "$shim_probe_dir" ] && rm -rf "$shim_probe_dir"
if [ "$shim_ok" = 1 ]; then
  ok "шим (врапперы): все утилиты стартуют при PATH=шим ($OS_UNAME)"
else
  bad "шим (врапперы): утилита ${shim_bad_util:-?} не стартует при PATH=шим ($OS_UNAME)"
fi

# ---- 1. юнит: stand_pick_ports -------------------------------------------
# shellcheck disable=SC1091
source "$STAND_DIR/stand_ports.sh"

ports="$(stand_pick_ports 3)"
read -r P1 P2 P3 <<<"$ports"
if [ -n "$P1" ] && [ -n "$P2" ] && [ -n "$P3" ] && [ "$P1" != "$P2" ] && [ "$P2" != "$P3" ] && [ "$P1" != "$P3" ] \
   && [ "$P1" -gt 0 ] && [ "$P2" -gt 0 ] && [ "$P3" -gt 0 ]; then
  ok "stand_pick_ports 3 → 3 различных свободных порта ($P1 $P2 $P3)"
else
  bad "stand_pick_ports 3 → '$ports' (ожидались 3 различных положительных)"
fi

if ( PATH="$SHIM" stand_pick_ports 1 ) 2>/dev/null; then
  bad "stand_pick_ports без python3 → RC=0 (ожидался ненулевой)"
else
  ok "stand_pick_ports без python3 → громкий отказ"
fi

if ( stand_pick_ports ) 2>/dev/null; then
  bad "stand_pick_ports без аргумента → RC=0 (ожидался ненулевой)"
else
  ok "stand_pick_ports без аргумента → громкий отказ"
fi

# ---- 2. негатив-пин: отказ подбора роняет каждый скрипт до процессов -----
# bash — абсолютным путём: env резолвит аргумент по новому PATH только если
# он относительный, абсолютный путь исполняется как есть — скрипт реально
# стартует. Здоровый скрипт умирает на подборе: rc≠0, в stderr отказ
# python3, say-прогресса в stdout нет (подбор до первой say-строки).
# BASH_BIN задан один раз при сборке шима выше (#2511).
for f in "${SCRIPTS[@]}"; do
  timeout 15 env PATH="$SHIM" "$BASH_BIN" "$STAND_DIR/$f" \
    >"$OUT_DIR/$f.out" 2>"$OUT_DIR/$f.err"
  rc=$?
  if [ "$rc" -ne 0 ] \
     && grep -Eqi 'python3.*(not found|no such file)' "$OUT_DIR/$f.err" \
     && ! grep -qF '[e2e' "$OUT_DIR/$f.out"; then
    ok "$f: отказ подбора роняет прогон на присваивании (rc=$rc, python3 отсутствует, say-прогресса нет)"
  else
    bad "$f: смерть не на подборе портов (rc=$rc; хвост stderr: $(tail -n 1 "$OUT_DIR/$f.err"); say-строк в stdout: $(grep -cF '[e2e' "$OUT_DIR/$f.out"))"
  fi
done

# ---- 3. интеграция: mock.started строго за биндом -------------------------
# На Windows-оболочке бинарь собран cargo как .exe (#2511); слушатель
# секции — python3: нет python3 в окружении сьюта — доказанный рантаймом
# скип секции целиком, а не downstream-смерть на слушателе.
if ! command -v python3 >/dev/null 2>&1; then
  skip "секция 3 (mock.started): нет python3 в окружении сьюта" "слушатель занятого порта не поднять без python3"
else
MOCK_BIN="$SERVER_DIR/target/debug/mock_opencode$BIN_SUFFIX"
if [ ! -x "$MOCK_BIN" ]; then
  (cd "$SERVER_DIR" && cargo build -q --bin mock_opencode) || { bad "сборка mock_opencode"; finish; exit 1; }
fi

LOG="$(mktemp)"
free_pair="$(stand_pick_ports 2)"
read -r P_BUSY P_FREE <<<"$free_pair"

# слушатель занимает P_BUSY
python3 - "$P_BUSY" <<'PY' &
import socket, sys, time
s = socket.socket(); s.bind(("127.0.0.1", int(sys.argv[1]))); s.listen(1)
print("ready", flush=True); time.sleep(60)
PY
OCC_PID=$!
# ждём готовности слушателя (строка ready)
for _ in $(seq 1 50); do kill -0 "$OCC_PID" 2>/dev/null || break; sleep 0.1; done

# 3a: занятый порт — смерть без «mock.started»
rm -f "$LOG"
MOCK_PORT="$P_BUSY" MOCK_MODE=plain "$MOCK_BIN" >"$LOG" 2>&1
rc=$?
if [ "$rc" -ne 0 ] && ! grep -q '"event":"mock.started"' "$LOG"; then
  ok "мок на занятом порту $P_BUSY: rc=$rc, mock.started в логе нет"
else
  bad "мок на занятом порту $P_BUSY: rc=$rc, started в логе $(grep -c 'mock.started' "$LOG") — маскировка вернулась"
fi

# 3b: свободный порт — started с фактическим портом, requested == actual
rm -f "$LOG"
MOCK_PORT="$P_FREE" MOCK_MODE=plain "$MOCK_BIN" >"$LOG" 2>&1 &
MOCK_PID=$!
up="no"
for _ in $(seq 1 100); do
  grep -q '"event":"mock.started"' "$LOG" && { up="yes"; break; }
  sleep 0.1
done
if [ "$up" = "yes" ] && grep -q "\"requested_port\":$P_FREE,\"port\":$P_FREE" "$LOG"; then
  ok "мок на свободном порту $P_FREE: mock.started после бинда, requested_port == port"
else
  bad "мок на свободном порту $P_FREE: up=$up, started-строка: $(grep -o '"event":"mock.started".*' "$LOG" | head -1)"
fi
kill "$MOCK_PID" 2>/dev/null
kill "$OCC_PID" 2>/dev/null
fi # python3 есть — секция 3 выполнена; нет — SKIP выше (#2511)

# ---- 4. порт-блок e2e.sh на контракте --------------------------------------
# Порт-блок e2e.sh (подбор + присваивания) исполняется в песочнице как
# есть — поведение, не строки:
#   4a. дефолтный путь (без оверрайдов): все 3 переменных живы и различны.
#   4b. оверрайды PORT_SRV/PORT_MOCK/MOCK2_PORT берутся как есть — подбор
#       их не перетирает.
PORT_BLOCK="$(awk '/^ports="\$\(stand_pick_ports/{f=1} f{print} /^MOCK2_PORT="/{exit}' "$STAND_DIR/e2e.sh")"

run_port_block() { # env-оверрайды зовущего проходят в подшеллку как есть
  (
    set -euo pipefail
    # shellcheck disable=SC1091
    source "$STAND_DIR/stand_ports.sh"
    eval "$PORT_BLOCK"
    # shellcheck disable=SC2153 # переменные присваивает eval порт-блока — shellcheck не видит
    alls="$PORT_SRV $PORT_MOCK $MOCK2_PORT"
    # shellcheck disable=SC2086 # $alls режется на 3 порта намеренно (sort -u построчно)
    [ "$(printf '%s\n' $alls | sort -u | wc -l)" = 3 ] \
      && [ "$PORT_SRV" -gt 0 ] && [ "$MOCK2_PORT" -gt 0 ] \
      && echo "$alls"
  )
}

if run_port_block; then
  ok "e2e.sh порт-блок (дефолт): 3 переменных живы и различны"
else
  bad "e2e.sh порт-блок (дефолт): порты не сошлись из подбора (см. вывод выше)"
fi

if out3="$(PORT_SRV=18101 PORT_MOCK=18102 MOCK2_PORT=18103 run_port_block 2>&1)" \
   && [ "$out3" = "18101 18102 18103" ]; then
  ok "e2e.sh порт-блок: все 3 оверрайда взяты как есть ($out3)"
else
  bad "e2e.sh порт-блок: оверрайды не уважены (вышло: '$(PORT_SRV=18101 PORT_MOCK=18102 MOCK2_PORT=18103 run_port_block 2>&1 | tail -1)')"
fi

#   4c. структурный пин: арифметики «((» в извлечённом порт-блоке нет —
#       любая форма деривации (включая «обе переменные присвоены», которую
#       4a/4b поведенчески не различают) красит по построению: контрактом
#       порт — оверрайд или подбор, вычислений в блоке быть не должно.
if grep -qF '((' <<<"$PORT_BLOCK"; then
  bad "e2e.sh порт-блок: арифметика деривации в блоке — снесённый класс болезни вернулся"
else
  ok "e2e.sh порт-блок: арифметики деривации нет (структурный пин)"
fi

# ---- 5. срез секций стенда не несёт секции активации (#1822) ---------------
# Хелпер stand_config.sh режет allow-list обязательных секций validate_runtime
# из живого конфига; секции активации ([quota] #1822; хвосты того же класса
# [notify]/[oauth]) в конфиг стенда не едут: стенд объявлен «без
# GitHub/LLM» — секция без env даёт громкий отказ старта, с экспортированным
# ключом — живой api.z.ai на тиках стенда. Поведенческая сторона — прогон
# реального хелпера по реальному живому конфигу; структурная — у скриптов
# стендов нет локальных копий среза «до конца файла» (класс болезни #1822:
# срез тащит любую новую хвостовую секцию в конфиги всех стендов).
PROBE_CFG="$OUT_DIR/stand_config_probe.toml"
: > "$PROBE_CFG"
# shellcheck disable=SC1091
if source "$STAND_DIR/stand_config.sh" && stand_append_runtime_sections "$PROBE_CFG"; then
  # Множество заголовков пробы сверяется с allow-list ровно: не хватает
  # обязательной — красит, лишняя (утечка секции активации или мусора) —
  # красит тоже; списки missing/leaked не нужны.
  got="$(grep -oE '^\[[^]]+\]' "$PROBE_CFG" | sed 's/^\[\(.*\)\]$/\1/' | sort)"
  want="$(printf '%s\n' db search pipeline api github blob | sort)"
  if [ "$got" = "$want" ]; then
    ok "срез стенда: множество секций == allow-list validate_runtime, активации нет"
  else
    bad "срез стенда: множество секций != allow-list — лишнее/недостающее: $(diff <(printf '%s\n' "$want") <(printf '%s\n' "$got") | grep -E '^[<>]' | tr '\n' ' ')"
  fi
else
  bad "срез стенда: хелпер stand_config.sh упал"
fi

# (б) гарды #1837: цель, уже несущая часть секций (memory-конфиг с #1833
# полный сам), не получает дублей заголовков — дописывается только
# недостающее; слепое дополнение давало duplicate key и мёртвый старт.
PROBE_CFG2="$OUT_DIR/stand_config_guard_probe.toml"
: > "$PROBE_CFG2"
# shellcheck disable=SC1091
if source "$STAND_DIR/stand_config.sh" \
   && { stand_slice_section "$SERVER_DIR/config.toml" pipeline >> "$PROBE_CFG2"; \
        stand_slice_section "$SERVER_DIR/config.toml" search >> "$PROBE_CFG2"; } \
   && stand_append_runtime_sections "$PROBE_CFG2"; then
  dups="$(grep -oE '^\[[^]]+\]' "$PROBE_CFG2" | sort | uniq -d)"
  got2="$(grep -oE '^\[[^]]+\]' "$PROBE_CFG2" | sed 's/^\[\(.*\)\]$/\1/' | sort)"
  if [ -z "$dups" ] && [ "$got2" = "$want" ]; then
    ok "гарды среза: цель с живыми секциями без дублей, множество == allow-list"
  else
    bad "гарды среза: дубли '$dups' или множество != allow-list"
  fi
else
  bad "гарды среза: прогон хелпера над предзасеянной целью упал"
fi

# Структурная сторона по всем скриптам стендов, кроме самих хелперов:
# класс болезни #1822 (локальный срез «до конца файла» тащит любую новую
# хвостовую секцию в конфиг стенда) ловится в четвёртом и будущих скриптах.
for f in "$STAND_DIR"/*.sh; do
  case "$(basename "$f")" in stand_ports.sh|stand_config.sh) continue ;; esac
  # Детектор класса: локальная функция среза ИЛИ любой sed-диапазон
  # «от секции до конца файла» — хвост `]/,$p` (и экранированная форма
  # `]/,\$p` в двойных кавычках) как общий литерал всех форм, включая
  # срез от другой секции без имени функции.
  # SC2016 выключен: `\$` в одинарных кавычках — литеральный доллар
  # ERE-паттерна (опциональный бэкслеш экранирования), не подстановка.
  # shellcheck disable=SC2016
  if grep -qE '^(stand_)?append_runtime_sections\(\)' "$f" \
     || grep -qE ']/,\\?\$p' "$f"; then
    bad "$(basename "$f"): локальная копия среза секций — класс болезни #1822 вернулся, режь через stand_config.sh"
  else
    ok "$(basename "$f"): локальной копии среза нет (stand_config.sh)"
  fi
done

# ---- 6. самотест гарда матрицы стендов (#2391, тестовая фаза) -------------
# Гард check_stand_matrix.sh гоняется в CI на настоящей матрице, но его
# собственная логика (дубли, tier вне smoke/full, расхождение множеств)
# оставалась непокрытой: сломанный гард молча пропускал бы строку стенда.
# Реплика-layout в OUT_DIR: копия настоящего гарда + фейковые стенд-файлы
# + матрица; каждая мутация матрицы обязана краснеть с названной причиной.
GUARD_ROOT="$OUT_DIR/guard_replica"
mkdir -p "$GUARD_ROOT/server/ops/stand/tests" "$GUARD_ROOT/server/crates/server/tests"
cp "$STAND_DIR/tests/check_stand_matrix.sh" "$GUARD_ROOT/server/ops/stand/tests/"
: > "$GUARD_ROOT/server/crates/server/tests/alpha_stand_e2e.rs"
: > "$GUARD_ROOT/server/crates/server/tests/beta_stand_e2e.rs"
GUARD_MATRIX="$GUARD_ROOT/server/ops/stand/e2e-matrix.txt"
GUARD_SCRIPT="$GUARD_ROOT/server/ops/stand/tests/check_stand_matrix.sh"
guard_run() { bash "$GUARD_SCRIPT" >"$OUT_DIR/guard_out.txt" 2>"$OUT_DIR/guard_err.txt"; }
printf '# реплика\n\nalpha_stand_e2e smoke\nbeta_stand_e2e full\n' > "$GUARD_MATRIX"

guard_run; guard_rc=$?
if [ "$guard_rc" = 0 ]; then
  ok "гард матрицы: совпадающая реплика зелёная"
else
  bad "гард матрицы: совпадающая реплика красная (rc=$guard_rc): $(cat "$OUT_DIR/guard_err.txt")"
fi

printf 'alpha_stand_e2e smoke\n' >> "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ] && grep -q "дубли" "$OUT_DIR/guard_err.txt"; then
  ok "гард матрицы: дубль stem краснеет"
else
  bad "гард матрицы: дубль stem пропущен (rc=$guard_rc)"
fi

printf '# реплика\n\nalpha_stand_e2e sometimes\nbeta_stand_e2e full\n' > "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ] && grep -q "tier" "$OUT_DIR/guard_err.txt"; then
  ok "гард матрицы: tier вне smoke/full краснеет"
else
  bad "гард матрицы: tier вне smoke/full пропущен (rc=$guard_rc)"
fi

printf '# реплика\n\nalpha_stand_e2e smoke\n' > "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ]; then
  ok "гард матрицы: отсутствующий stem краснеет"
else
  bad "гард матрицы: отсутствующий stem пропущен (rc=$guard_rc)"
fi

printf '# реплика\n\nalpha_stand_e2e smoke\nbeta_stand_e2e full\nghost_stand_e2e smoke\n' > "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ]; then
  ok "гард матрицы: призрачный stem краснеет"
else
  bad "гард матрицы: призрачный stem пропущен (rc=$guard_rc)"
fi

printf '# реплика\n\nalpha_stand_e2e smoke junk\nbeta_stand_e2e full\n' > "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ] && grep -q "формата" "$OUT_DIR/guard_err.txt"; then
  ok "гард матрицы: строка с лишним полем краснеет"
else
  bad "гард матрицы: строка с лишним полем пропущена (rc=$guard_rc)"
fi

rm "$GUARD_MATRIX"
guard_run; guard_rc=$?
if [ "$guard_rc" != 0 ] && grep -q "матрица не найдена" "$OUT_DIR/guard_err.txt"; then
  ok "гард матрицы: отсутствующий файл матрицы краснеет"
else
  bad "гард матрицы: отсутствующий файл матрицы пропущен (rc=$guard_rc)"
fi

# ---- 7. пин запаса тика фазы 5 (#2155) ------------------------------------
# Воспроизведение живёт в scratch, поэтому машинный пин читает оба числа
# из носителей: MOCK_STEP_MS фазы 5 и poll_sec общего конфига стенда.
step="$(awk '/^say "фаза 5:/,/^say "фаза 5 ок/{if (match($0,/MOCK_STEP_MS=[0-9]+/)) {print substr($0,RSTART+13,RLENGTH-13); exit}}' "$STAND_DIR/e2e.sh")"
poll="$(awk '$1=="poll_sec" && $2=="="{print $3; exit}' "$SERVER_DIR/ops/config.memory.toml")"
if [[ "$step" =~ ^[0-9]+$ && "$poll" =~ ^[0-9]+$ ]] && [ $((step - poll * 1000)) -ge 5000 ]; then
  ok "e2e.sh фаза 5: запас тика ${step} мс - ${poll} с >= 5 с"
else
  bad "e2e.sh фаза 5: запас тика менее 5 с (step=[$step], poll=[$poll])"
fi

# ---- 8. boundary-смоук: исполняемый старт рецептов конфига (#2485) ---------
# Статичный пин раздела 5 сверяется с allow-list внутри самого сьюта —
# новое обязательное поле validate_runtime без правки среза его не красит
# (класс болезни #2434). Смоук стартует настоящий сервер в observe с
# рецептами стендов и пробует /health: процесс умер до бинда (ошибка
# Config::load/validate_runtime) — красное с хвостом лога; 200 — зелёное.
# Бинарь собирается БЕЗУСЛОВНО, как у четырёх стенд-скриптов: паттерн
# build-if-missing раздела 3 (мок) сюда не переносится — предсуществующий
# target/debug/uwuwu-server у локального запуска слепил бы смоук ровно в
# главном сценарии (новое поле валидации в коде на старом бинаре зелёное).
# Доставка на PR — триггер changes-case в ci.yml (срез 2 этой задачи).
# Срез собирает хелперы stand_config.sh — исходник source'ят здесь же,
# как в разделе 5; cd перед source у скриптов стендов смоук не ловит
# (остаток класса — мастерный полный e2e, записан в теле #2485).
unset UWUWU_MEMORY_ROUTES_JSON UWUWU_MEMORY_MODELS_JSON DATABASE_URL \
      UWUWU_SERVER_CONFIG UWUWU_HUB_DRIVER UWUWU_EXECUTOR_URL

SRV_BIN="$SERVER_DIR/target/debug/uwuwu-server$BIN_SUFFIX"
(cd "$SERVER_DIR" && cargo build -q --bin uwuwu-server) \
  || { bad "boundary-смоук: безусловная сборка uwuwu-server упала"; finish; exit 1; }

smoke_recipe() { # $1 — метка, $2 — конфиг, $3 — порт сервера, $4 — мёртвый порт исполнителя
  local label="$1" cfg="$2" p_srv="$3" p_dead="$4"
  local log="$OUT_DIR/smoke-$label.log" pid tNow deadline code=""
  UWUWU_SERVER_CONFIG="$cfg" UWUWU_HUB_DRIVER=memory \
  UWUWU_SERVER_STATE="$OUT_DIR/state-$label.json" PORT="$p_srv" \
  UWUWU_SERVER_MODE=observe \
  UWUWU_OAUTH_LOGIN_PASSWORD=mockpass UWUWU_OPENCODE_PASSWORD=mockpass \
  GH_TOKEN=stand-smoke-dummy UWUWU_EXECUTOR_URL="http://127.0.0.1:$p_dead" \
  RUST_LOG=info \
    "$SRV_BIN" >"$log" 2>&1 &
  pid=$!
  deadline=$(( $(date +%s) + 30 ))
  while :; do
    if ! kill -0 "$pid" 2>/dev/null; then
      echo "smoke $label: процесс умер до /health; хвост лога сервера:" >&2
      tail -n 15 "$log" >&2
      return 1
    fi
    code="$(curl -s --max-time 2 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p_srv/health" || true)"
    if [ "$code" = "200" ]; then
      kill "$pid" 2>/dev/null
      wait "$pid" 2>/dev/null
      return 0
    fi
    tNow="$(date +%s)"
    if [ "$tNow" -ge "$deadline" ]; then
      echo "smoke $label: /health не ответил за 30 с (последний код: ${code:-нет ответа}); хвост лога:" >&2
      tail -n 15 "$log" >&2
      kill "$pid" 2>/dev/null
      wait "$pid" 2>/dev/null
      return 1
    fi
    sleep 1
  done
}

# R1 «срез»: минимальная шапка целиком + обязательные секции живого
# config.toml хелпером стендов + loopback-[oauth] на фактический порт.
# Порт подбирать ДО дописки oauth (issuer обязан совпасть со стартом) —
# поэтому конфиг собирается здесь, а не внутри smoke_one.
mkdir -p "$OUT_DIR/checkout" "$OUT_DIR/env-root"
R1_PAIR="$(stand_pick_ports 2)" || { bad "смоук R1: подбор портов упал"; finish; exit 1; }
read -r R1_PORT R1_DEAD <<<"$R1_PAIR"
R1_CFG="$OUT_DIR/smoke-slice.toml"
cat > "$R1_CFG" <<EOF
mode = "live"
poll_sec = 10
port = $R1_PORT

[policy]
cup = 1
peak = { enabled = false, start_min = 0, end_min = 0 }

[[project]]
name = "uwuwu"
repo = "yurvon-screamo/uwuwu-agent"
checkout = "$OUT_DIR/checkout"
env_root = "$OUT_DIR/env-root"
EOF
# shellcheck disable=SC1091
if source "$STAND_DIR/stand_config.sh" \
   && stand_append_runtime_sections "$R1_CFG" \
   && stand_append_oauth_section "$R1_CFG" "$R1_PORT"; then
  if smoke_recipe R1 "$R1_CFG" "$R1_PORT" "$R1_DEAD"; then
    ok "смоук R1 (срез живого config.toml): сервер поднялся, /health 200 (порт $R1_PORT)"
  else
    bad "смоук R1 (срез живого config.toml): старт/проба красные (хвост лога — в stderr выше)"
  fi
else
  bad "смоук R1: сборка конфига среза упала"
fi

# R2/R3/R4: копии committed-рецептов + loopback-[oauth]. R3 — только
# файловый уровень фазы 3: маршруты UWUWU_MEMORY_ROUTES_JSON и живые моки
# проба не повторяет (маршрутный класс остаётся за мастерной фазой 3).
for spec in "R2:config.memory.toml" "R3:config.memory-multi.toml" "R4:config.mock.toml"; do
  label="${spec%%:*}"; src_file="${spec#*:}"
  dst="$OUT_DIR/smoke-$label.toml"
  cp "$SERVER_DIR/ops/$src_file" "$dst"
  pair_r="$(stand_pick_ports 2)" || { bad "смоук $label: подбор портов упал"; continue; }
  read -r p_r p_d_r <<<"$pair_r"
  # shellcheck disable=SC1091
  if source "$STAND_DIR/stand_config.sh" && stand_append_oauth_section "$dst" "$p_r"; then
    if smoke_recipe "$label" "$dst" "$p_r" "$p_d_r"; then
      ok "смоук $label ($src_file): сервер поднялся, /health 200 (порт $p_r)"
    else
      bad "смоук $label ($src_file): старт/проба красные (хвост лога — в stderr выше)"
    fi
  else
    bad "смоук $label: дописка oauth упала"
  fi
done

# Структурный трипваер скриптов (не доказательство): каждый скрипт стендов
# обязан звать stand_append_oauth_section и ставить UWUWU_HUB_DRIVER=memory —
# новый скрипт со своим стартом без этих строк красится здесь. Поведенчески
# пропуск в конкретном скрипте ловит только его полный прогон (master e2e).
for f in "${SCRIPTS[@]}"; do
  if grep -qF 'stand_append_oauth_section' "$STAND_DIR/$f" \
     && grep -qF 'UWUWU_HUB_DRIVER=memory' "$STAND_DIR/$f"; then
    ok "$f: трипваер — oauth-подписка и memory-драйвер на месте"
  else
    bad "$f: трипваер — нет stand_append_oauth_section или UWUWU_HUB_DRIVER=memory"
  fi
done

# Триггер-пин доставки (фаза тестирования #2485): смоук выше едет на PR
# только если changes-case в ci.yml ставит stand=true на путях конфига.
# Пин исполняет shipped case-блок как есть (extract из ci.yml, не копию
# логики в сьюте): порядок веток доказывается поведением — config.rs выше
# generic server/crates/*, иначе stand остался бы false; снос stand=true,
# расширение на main.rs/example или перенос блока краснят пробы.
CI_YML="$SERVER_DIR/../.github/workflows/ci.yml"
CASE_FILE="$OUT_DIR/ci-changes-case.sh"
awk -v needle='case "$f" in' 'index($0, needle) { on = 1 } on { print } on && /esac/ { exit }' \
  "$CI_YML" > "$CASE_FILE"
if grep -q 'esac' "$CASE_FILE"; then
  ok "триггер ci.yml: case-блок changes-джобы извлекается как есть"
else
  bad "триггер ci.yml: case-блок changes-джобы не найден (extract пуст)"
fi
trigger_probe() { # $1 — путь в диффе PR, $2 — ожидаемый rust, $3 — ожидаемый stand, $4 — метка
  local probe_out got_rust got_stand
  # shellcheck disable=SC1090,SC2034
  probe_out="$(rust=false; stand=false; plugins=false; scripts=false; ui=false; f="$1"; source "$CASE_FILE" >/dev/null 2>&1; printf '%s %s' "$rust" "$stand")"
  read -r got_rust got_stand <<<"$probe_out"
  if [ "$got_rust" = "$2" ] && [ "$got_stand" = "$3" ]; then
    ok "триггер ci.yml: $4 → rust=$2 stand=$3"
  else
    bad "триггер ci.yml: $4 → rust=$got_rust stand=$got_stand (ожидалось rust=$2 stand=$3)"
  fi
}
trigger_probe "server/crates/server/src/config.rs" true true "config.rs (валидация)"
trigger_probe "server/config.toml" false true "config.toml (источник среза)"
trigger_probe "server/ops/config.memory.toml" false true "config.memory.toml (рецепт R2)"
trigger_probe "server/ops/config.memory-multi.toml" false true "config.memory-multi.toml (рецепт R3)"
trigger_probe "server/ops/config.mock.toml" false true "config.mock.toml (рецепт R4)"
trigger_probe "server/config.example.toml" false false "config.example.toml (осознанное исключение)"
trigger_probe "server/crates/server/src/main.rs" true false "main.rs (generic rust, без stand)"

# ---- 9. фаза 19 e2e.sh: снятые секции конфига не дописываются (#2601)--------
# Регресс #2601: фаза 19 дописывала в конфиг снятую секцию [judge]; корень
# Config под deny_unknown_fields (#2475) отказывает такому старту с именем
# поля — фаза умирала на health мимо fail(). Живой e2e ловит это поздно;
# пин здесь — структурный трипваер по блоку самой фазы (якорь — её
# собственные границы: комментарий «фаза 19 (#1884)» … say «фаза 19 ок»),
# а не по проза-упоминаниям в комментариях. Формы дописки заголовка снятой
# секции, которые красит детектор ниже (не-комментарные строки): голая
# строка заголовка, возможно с отступом (heredoc), и заголовок в кавычках
# на строке с редиректом/printf/echo/cat (printf '%s\n' '[judge]' >>…);
# CONFIG_1884 — любое обращение к производному конфигу фазы.
# Поведенческая сторона класса — unit-пин
# legacy_executor_section_refuses_start_naming_the_field
# (config_startup_contract.rs, тот же deny_unknown_fields) и живой тик
# фазы 19 в полном e2e.
legacy_append_in() { # $1 — текст блока/файла; rc=0 — дописка снятой секции найдена
  local nocmt quoted
  nocmt="$(grep -vE '^[[:space:]]*#' <<<"$1" || true)"
  grep -qE '^[[:space:]]*\[(judge|bots|notify|executor)\]' <<<"$nocmt" && return 0
  quoted="$(grep -E "['\"]\[(judge|bots|notify|executor)\]['\"]" <<<"$nocmt" || true)"
  [ -n "$quoted" ] && grep -qE '(>>|printf|echo|cat[[:space:]])' <<<"$quoted" && return 0
  return 1
}
PHASE19_BLOCK="$(awk '/^# фаза 19 \(#1884\):/{on=1} on{print} on && /^say "фаза 19 ок/{exit}' "$STAND_DIR/e2e.sh")"
if [ -z "$PHASE19_BLOCK" ]; then
  bad "e2e.sh фаза 19: якорь блока фазы 19 не найден (пин слеп)"
elif grep -q 'CONFIG_1884' <<<"$PHASE19_BLOCK" \
   || legacy_append_in "$PHASE19_BLOCK"; then
  bad "e2e.sh фаза 19: дописка снятой секции/производного конфига вернулась (CONFIG_1884 или заголовок снятой секции в блоке фазы)"
else
  ok "e2e.sh фаза 19: снятые секции в конфиг не дописываются (нет CONFIG_1884 и заголовков снятых секций ни в одной форме дописки)"
fi
# Проба B ослаблена до допуска пробелов/кавычек вокруг $CONFIG и текста
# fail: рефакторинг строки старта без смены поведения пин не красит.
if [ -n "$PHASE19_BLOCK" ] \
   && grep -qE "UWUWU_SERVER_CONFIG=[\"']?\\\$CONFIG[\"']?([[:space:]]|\$)" <<<"$PHASE19_BLOCK" \
   && grep -qE "\\|\\|[[:space:]]*fail[[:space:]]+[\"']?фаза 19:" <<<"$PHASE19_BLOCK"; then
  ok "e2e.sh фаза 19: старт от исходного CONFIG под fail-обёрткой health"
else
  bad "e2e.sh фаза 19: нет старта от исходного CONFIG или fail-обёртки health (пин/старт разъехались)"
fi
legacy_headers=""
for f in "$STAND_DIR"/*.sh; do
  legacy_append_in "$(cat "$f")" && legacy_headers="$legacy_headers $(basename "$f")"
done
if [ -z "$legacy_headers" ]; then
  ok "стенд-скрипты: дописок снятых секций в исполняемых строках ни в одном .sh нет"
else
  bad "стенд-скрипты: дописка снятой секции в:$legacy_headers"
fi

# ---- 10. единый источник моделей стендов (#2629) ---------------------------
# Класс #2597: три ожидания спавна жили литералами и разошлись с
# fallback-картой memory-режима. Теперь значения алиасов — константы
# TEST_FIXTURE_*_MODEL в usecase: их читают fallback бинаря, test_aliases
# и Rust-стенды (ожидания выводятся из models_fixture). Shell константы
# импортировать не может: литерал фазы 16 остаётся, но гард сверяет его
# с источником локально. По построению НЕ накрыто: e2e_peak.sh (легитимно
# несёт прод-провайдеры пик-гейта) и peak_provider фикстуры; комментарии
# детектор не красит (прецедент §9) — исторические упоминания продовых
# провайдеров в комментариях ложными красными не становятся. Формы
# литерала: слэш-форма модели (opencode-go/...) и голый провайдер в
# кавычках (provider = "opencode-go" — форма инстанса #2597 для квотного
# стенда, где слэша нет по построению).
model_pin_prod_literal_in() { # $1 — текст; rc=0 — прод-литерал в не-комментарной строке
  local nocmt
  nocmt="$(grep -vE '^[[:space:]]*(//|#)' <<<"$1" || true)"
  grep -qE '(opencode-go|zai-coding-plan)(/|")' <<<"$nocmt"
}
phase16_model_literal_in() { # $1 — текст блока; эхо литерала ожидания фазы 16 или пусто
  grep -oE 'bound\.get\("model"\) == "[^"]+"' <<<"$1" | head -1 | sed 's/.*== "//; s/"$//'
}
ANALYST_STAND="$SERVER_DIR/crates/server/tests/analyst_review_wave_stand_e2e.rs"
QUOTA_STAND="$SERVER_DIR/crates/server/tests/quota_limit_pause_stand_e2e.rs"
PHASE16_BLOCK="$(awk '/^say "фаза 16:/{on=1} on{print} on && /^say "фаза 16 ок:/{exit}' "$STAND_DIR/e2e.sh")"
COMMON_CONST="$(grep -oE 'pub const TEST_FIXTURE_COMMON_MODEL: &str = "[^"]+"' "$SERVER_DIR/crates/usecase/src/model_aliases.rs" | head -1 | sed 's/.*= "//; s/"$//')"
PHASE16_MODEL="$(phase16_model_literal_in "$PHASE16_BLOCK")"
if [ -z "$PHASE16_BLOCK" ]; then
  bad "модели стендов (#2629): якорь блока фазы 16 (say «фаза 16:» … «фаза 16 ок:») не найден — гард слеп"
elif [ -z "$COMMON_CONST" ]; then
  bad "модели стендов (#2629): якорь TEST_FIXTURE_COMMON_MODEL в model_aliases.rs не извлечён — гард слеп"
elif [ -z "$PHASE16_MODEL" ]; then
  bad "модели стендов (#2629): литерал ожидания фазы 16 (bound.get(\"model\")) не извлечён из e2e.sh — гард слеп"
elif [ "$PHASE16_MODEL" != "$COMMON_CONST" ]; then
  bad "модели стендов (#2629): фаза 16 ждёт '$PHASE16_MODEL', источник TEST_FIXTURE_COMMON_MODEL = '$COMMON_CONST' — расхождение (класс #2597)"
else
  ok "модели стендов (#2629): литерал фазы 16 == TEST_FIXTURE_COMMON_MODEL ($COMMON_CONST)"
fi
for stand_file in "$ANALYST_STAND" "$QUOTA_STAND"; do
  hits="$(awk '/(opencode-go|zai-coding-plan)(\/|")/ && $0 !~ /^[[:space:]]*(\/\/|#)/ {print FILENAME":"FNR}' "$stand_file")"
  if [ -n "$hits" ]; then
    bad "модели стендов (#2629): прод-литерал в $(basename "$stand_file") (${hits}) — ожидание обязано выводиться из models_fixture"
  else
    ok "модели стендов (#2629): прод-литералов в $(basename "$stand_file") нет"
  fi
done
if [ -n "$PHASE16_BLOCK" ] && model_pin_prod_literal_in "$PHASE16_BLOCK"; then
  bad "модели стендов (#2629): прод-литерал в блоке фазы 16 e2e.sh"
elif [ -n "$PHASE16_BLOCK" ]; then
  ok "модели стендов (#2629): прод-литералов в блоке фазы 16 нет"
fi
# Self-test гарда репликами (§6): зелёная реплика проходит обе проверки,
# прод-литерал и рассинхрон обязаны краснеть — слепого пина не будет.
REPLICA_OK='assert bound.get("model") == "'"$COMMON_CONST"'", "ok"
'
REPLICA_PROD='assert bound.get("model") == "opencode-go/hy4-flash-free", "prod"
'
REPLICA_DESYNC='assert bound.get("model") == "test/other-model#high", "desync"
'
replica_model="$(phase16_model_literal_in "$REPLICA_OK")"
if [ "$replica_model" = "$COMMON_CONST" ] && ! model_pin_prod_literal_in "$REPLICA_OK"; then
  ok "гард моделей (#2629): зелёная реплика проходит обе проверки"
else
  bad "гард моделей (#2629): зелёная реплика красная — детектор сломан"
fi
if model_pin_prod_literal_in "$REPLICA_PROD"; then
  ok "гард моделей (#2629): реплика с прод-литералом краснеет"
else
  bad "гард моделей (#2629): реплика с прод-литералом пропущена — слепой пин"
fi
REPLICA_BARE='provider = "opencode-go"
'
if model_pin_prod_literal_in "$REPLICA_BARE"; then
  ok "гард моделей (#2629): реплика с голым провайдером краснеет"
else
  bad "гард моделей (#2629): реплика с голым провайдером пропущена — слепой пин"
fi
if [ "$(phase16_model_literal_in "$REPLICA_DESYNC")" != "$COMMON_CONST" ]; then
  ok "гард моделей (#2629): реплика с рассинхроном краснеет"
else
  bad "гард моделей (#2629): реплика с рассинхроном пропущена — слепой пин"
fi

finish

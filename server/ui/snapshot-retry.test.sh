#!/usr/bin/env bash
# snapshot-retry.test.sh — стендовые проверки server/ui/snapshot-retry.sh (#2470).
#
# Что пинит (UC-1/NFT-1 из постановки #2470):
# - сигнатура SIGSEGV, затем зелень: pass и ровно 2 вызова команды;
# - сигнатура дважды: fail (код второй попытки) и ровно 2 вызова, третьего нет;
# - mismatch exit 101 без сигнатуры: fail с первого раза и ровно 1 вызов;
# - зелень с первого раза: pass и ровно 1 вызов;
# - сигнатура из stderr (cargo печатает отказ подпроцесса туда): pass со 2-го вызова;
# - частичная сигнатура (только `signal: 11` или только `SIGSEGV`): повтора нет;
# - сигнатура, затем уже mismatch: fail кодом 2-й попытки, ровно 2 вызова;
# - mismatch с кодом 42: код пробрасывается как есть, повтора нет;
# - сигнатура при зелёном первом запуске и код 139 с сигнатурой: зелень без повтора /
#   повтор по сигнатуре независимо от кода (тестер #2470, ветки вне исходного стенда);
# - вызов без команды: exit 2.
#
# Фикстура сигнатуры — дословная строка живого CI-лога попытки 1 рана
# 49104856007, а не выдумка автора скрипта. Стаб передаётся скрипту
# аргументом и считает вызовы файлом; GPU и сети стенд не требует.
# Запуск: bash server/ui/snapshot-retry.test.sh
# Выход: 0 — все проверки зелёные; 1 — есть провал.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$ROOT/snapshot-retry.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fail=0
pass=0
check() { # check <name> <expected-exit> <actual-exit>
  local name="$1" want="$2" got="$3"
  if [ "$got" -ne "$want" ]; then
    echo "FAIL: $name — exit $got, ожидался $want"; fail=$((fail + 1)); return
  fi
  echo "PASS: $name"; pass=$((pass + 1))
}
check_calls() { # check_calls <name> <expected-count>
  local name="$1" want="$2" got
  got="$(cat "$TMP/count.txt")"
  if [ "$got" != "$want" ]; then
    echo "FAIL: $name — вызовов $got, ожидалось $want"; fail=$((fail + 1)); return
  fi
  echo "PASS: $name ($got вызовов)"; pass=$((pass + 1))
}

cat > "$TMP/stub.sh" <<STUBEOF
#!/usr/bin/env bash
count=0
[ -f "$TMP/count.txt" ] && count="\$(cat "$TMP/count.txt")"
count=\$((count + 1))
printf '%s' "\$count" > "$TMP/count.txt"
mode="\$(cat "$TMP/mode.txt")"
case "\$mode" in
  segv_then_ok)
    if [ "\$count" -eq 1 ]; then
      echo "process didn't exit successfully: \`/home/runner/work/uwuwu-agent/uwuwu-agent/server/ui/target/debug/build/uwuwu-ui/045244f5561d9891/out/snapshot_board-045244f5561d9891\` (signal: 11, SIGSEGV: invalid memory reference)"
      exit 101
    fi
    echo "test result: ok"
    exit 0
    ;;
  segv_twice)
    echo "process didn't exit successfully: \`/home/runner/work/uwuwu-agent/uwuwu-agent/server/ui/target/debug/build/uwuwu-ui/045244f5561d9891/out/snapshot_board-045244f5561d9891\` (signal: 11, SIGSEGV: invalid memory reference)"
    exit 101
    ;;
  mismatch)
    echo "Image did not match snapshot"
    exit 101
    ;;
  ok)
    echo "test result: ok"
    exit 0
    ;;
  stderr_segv_then_ok)
    if [ "\$count" -eq 1 ]; then
      echo "process didn't exit successfully: \`x\` (signal: 11, SIGSEGV: invalid memory reference)" >&2
      exit 101
    fi
    echo "test result: ok"
    exit 0
    ;;
  partial_signal_only)
    echo "signal: 11 but nothing else"
    exit 101
    ;;
  partial_segv_only)
    echo "SIGSEGV happened elsewhere"
    exit 139
    ;;
  segv_then_mismatch)
    if [ "\$count" -eq 1 ]; then
      echo "process didn't exit successfully: \`x\` (signal: 11, SIGSEGV: invalid memory reference)"
      exit 101
    fi
    echo "Image did not match snapshot"
    exit 101
    ;;
  mismatch42)
    echo "Image did not match snapshot"
    exit 42
    ;;
  segv139_then_ok)
    if [ "\$count" -eq 1 ]; then
      echo "process didn't exit successfully: \`x\` (signal: 11, SIGSEGV: invalid memory reference)"
      exit 139
    fi
    echo "test result: ok"
    exit 0
    ;;
  ok_with_signature_text)
    echo "test result: ok (signal: 11, SIGSEGV: invalid memory reference)"
    exit 0
    ;;
esac
STUBEOF
chmod +x "$TMP/stub.sh"

reset_stub() { # reset_stub <mode>
  printf '%s' "$1" > "$TMP/mode.txt"
  printf '0' > "$TMP/count.txt"
}

bash -n "$SCRIPT"; check "bash -n" 0 $?
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck "$SCRIPT" > "$TMP/out.txt" 2>&1; check "shellcheck скрипта" 0 $?
else
  echo "SKIP: shellcheck скрипта (команда отсутствует в окружении)"
fi

bash "$SCRIPT" > "$TMP/out.txt" 2>&1; check "без команды — exit 2" 2 $?

reset_stub segv_then_ok
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "сигнатура, затем зелень — pass" 0 $?
check_calls "сигнатура, затем зелень — ровно один повтор" 2
if grep -qF "test result: ok" "$TMP/out.txt"; then
  echo "PASS: вывод команды стримится в stdout скрипта (tee)"; pass=$((pass + 1))
else
  echo "FAIL: вывод команды не проброшен в stdout скрипта"; fail=$((fail + 1))
fi

reset_stub segv_twice
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "сигнатура дважды — fail кодом 101" 101 $?
check_calls "сигнатура дважды — третьего запуска нет" 2

reset_stub mismatch
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "mismatch — fail кодом 101 с первого раза" 101 $?
check_calls "mismatch — повтора нет" 1

reset_stub ok
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "зелень с первого раза — pass" 0 $?
check_calls "зелень с первого раза — повтор не нужен" 1

reset_stub stderr_segv_then_ok
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "сигнатура из stderr, затем зелень — pass" 0 $?
check_calls "сигнатура из stderr — ровно один повтор" 2

reset_stub partial_signal_only
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "только signal: 11 без SIGSEGV — fail кодом 101" 101 $?
check_calls "частичная сигнатура signal: 11 — повтора нет" 1

reset_stub partial_segv_only
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "только SIGSEGV без signal: 11 — fail кодом 139" 139 $?
check_calls "частичная сигнатура SIGSEGV — повтора нет" 1

reset_stub segv_then_mismatch
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "сигнатура, затем mismatch — fail кодом 101" 101 $?
check_calls "сигнатура, затем mismatch — ровно два вызова" 2

reset_stub mismatch42
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "mismatch кодом 42 — проброс кода как есть" 42 $?
check_calls "mismatch кодом 42 — повтора нет" 1

reset_stub segv139_then_ok
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "сигнатура кодом 139, затем зелень — pass" 0 $?
check_calls "сигнатура кодом 139 — повтор независимо от кода" 2

reset_stub ok_with_signature_text
bash "$SCRIPT" bash "$TMP/stub.sh" > "$TMP/out.txt" 2>&1; check "зелень с текстом сигнатуры — pass" 0 $?
check_calls "зелень с текстом сигнатуры — повтора нет" 1

echo "---"
echo "PASS=$pass FAIL=$fail"
[ "$fail" -eq 0 ]

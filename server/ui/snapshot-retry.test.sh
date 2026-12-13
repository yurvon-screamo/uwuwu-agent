#!/usr/bin/env bash
# snapshot-retry.test.sh — стендовые проверки server/ui/snapshot-retry.sh (#2470).
#
# Что пинит (UC-1/NFT-1 из постановки #2470):
# - сигнатура SIGSEGV, затем зелень: pass и ровно 2 вызова команды;
# - сигнатура дважды: fail (код второй попытки) и ровно 2 вызова, третьего нет;
# - mismatch exit 101 без сигнатуры: fail с первого раза и ровно 1 вызов;
# - зелень с первого раза: pass и ровно 1 вызов;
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

echo "---"
echo "PASS=$pass FAIL=$fail"
[ "$fail" -eq 0 ]

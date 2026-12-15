#!/usr/bin/env bash
# sweep-merged-work-branches.test.sh — тесты классификатора свипа
# смерженных work/* (uwuwu#2541).
#
# Фикстуры: файлы ls-remote и JSON PR-ленты подаются через env-швы
# скрипта; apply идёт в локальный bare origin временного репозитория.
# Контроли с двух сторон: пересечения бакетов по приоритету, усечённая
# лента (stub gh всегда возвращает ровно лимит), пропуск батча при
# смене tip, успешное удаление кандидатов.
#
# Запуск: bash server/ops/sweep-merged-work-branches.test.sh
# Выход: 0 — все проверки пройдены; 1 — есть провал.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$SCRIPT_DIR/sweep-merged-work-branches.sh"
FAILURES=0
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

check() { # $1 — имя; $2 — ожидаемое (0 = ок)
  if [ "$2" -eq 0 ]; then echo "PASS: $1"; else echo "FAIL: $1"; FAILURES=$((FAILURES + 1)); fi
}

# --- Фикстура классификации -------------------------------------------
# tip SHA у веток — короткие маркеры вида aaa…; классификатор сравнивает строки.
mk_sha() { printf '%s\n' "$1" | md5sum | cut -d' ' -f1; }
S_CAND=$(mk_sha cand); S_DIV=$(mk_sha div);   S_OPEN=$(mk_sha open)
S_BASE=$(mk_sha base); S_DIVOPEN=$(mk_sha divopen)
S_CLOSED=$(mk_sha closed); S_NOPR=$(mk_sha nopr)
S_TWO_OLD=$(mk_sha twoold); S_TWO_NEW=$(mk_sha twonew)

cat > "$WORK/lsr.txt" <<EOF
$S_CAND refs/heads/work/cand
$S_DIV refs/heads/work/diverged
$S_OPEN refs/heads/work/openhead
$S_BASE refs/heads/work/openbase
$S_DIVOPEN refs/heads/work/div-open
$S_CLOSED refs/heads/work/closedonly
$S_NOPR refs/heads/work/nopr
$S_TWO_NEW refs/heads/work/twomerged
$S_TWO_OLD refs/heads/work/twomerged-oldtip
EOF

cat > "$WORK/prs.json" <<EOF
[
 {"number": 10, "state": "MERGED", "headRefName": "work/cand", "headRefOid": "$S_CAND", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"},
 {"number": 11, "state": "MERGED", "headRefName": "work/diverged", "headRefOid": "$(mk_sha div-pr)", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"},
 {"number": 12, "state": "OPEN", "headRefName": "work/openhead", "headRefOid": "$S_OPEN", "baseRefName": "master", "mergedAt": null},
 {"number": 13, "state": "OPEN", "headRefName": "work/other", "headRefOid": "$(mk_sha other)", "baseRefName": "work/openbase", "mergedAt": null},
 {"number": 14, "state": "MERGED", "headRefName": "work/div-open", "headRefOid": "$(mk_sha divopen-pr)", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"},
 {"number": 15, "state": "OPEN", "headRefName": "work/div-open", "headRefOid": "$S_DIVOPEN", "baseRefName": "master", "mergedAt": null},
 {"number": 16, "state": "CLOSED", "headRefName": "work/closedonly", "headRefOid": "$S_CLOSED", "baseRefName": "master", "mergedAt": null},
 {"number": 20, "state": "MERGED", "headRefName": "work/twomerged", "headRefOid": "$S_TWO_OLD", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"},
 {"number": 21, "state": "MERGED", "headRefName": "work/twomerged", "headRefOid": "$S_TWO_NEW", "baseRefName": "master", "mergedAt": "2026-01-02T00:00:00Z"},
 {"number": 22, "state": "MERGED", "headRefName": "work/twomerged-oldtip", "headRefOid": "$S_TWO_NEW", "baseRefName": "master", "mergedAt": "2026-01-02T00:00:00Z"}
]
EOF

OUT="$(UWUWU_SWEEP_LSREMOTE_FILE="$WORK/lsr.txt" UWUWU_SWEEP_PRS_FILE="$WORK/prs.json" bash "$SCRIPT" 2>&1)"
RC=$?
if [ $RC -eq 0 ]; then RES=0; else RES=1; fi
check "dry-run завершается успешно" "$RES"
grep -q "^CANDIDATE: 2$" <<<"$OUT"; check "CANDIDATE=2 (cand + twomerged с tip большего PR)" "$?"
grep -q "^OPEN_HEAD: 2$" <<<"$OUT"; check "OPEN_HEAD=2 (openhead + div-open пересечение)" "$?"
grep -q "^OPEN_BASE: 1$" <<<"$OUT"; check "OPEN_BASE=1" "$?"
grep -q "^DIVERGED: 2$" <<<"$OUT"; check "DIVERGED=2 (diverged + twomerged-oldtip)" "$?"
grep -q "^CLOSED: 1$" <<<"$OUT"; check "CLOSED=1" "$?"
grep -q "^NOPR: 1$" <<<"$OUT"; check "NOPR=1" "$?"

# --- Усечённая лента: stub gh всегда возвращает ровно --limit ----------
STUB="$WORK/bin"; mkdir -p "$STUB"
cat > "$STUB/gh" <<'STUBEOF'
#!/usr/bin/env bash
LIMIT=1000
while [ $# -gt 0 ]; do
  case "$1" in --limit) LIMIT="$2"; shift 2;; *) shift;; esac
done
python3 -c 'import json,sys; n=int(sys.argv[1]); print(json.dumps([{"number":i,"state":"MERGED","headRefName":"work/x","headRefOid":"0"*40,"baseRefName":"master","mergedAt":None} for i in range(n)]))' "$LIMIT"
STUBEOF
chmod +x "$STUB/gh"
OUT="$(PATH="$STUB:$PATH" UWUWU_SWEEP_LSREMOTE_FILE="$WORK/lsr.txt" bash "$SCRIPT" 2>&1)"
RC=$?
if [ $RC -ne 0 ]; then RES=0; else RES=1; fi
check "усечённая лента останавливает запуск (exit != 0)" "$RES"
grep -q "стоп без классификации" <<<"$OUT"; check "усечённая лента: стоп без классификации в выводе" "$?"
if grep -q "CANDIDATE:" <<<"$OUT"; then RES=1; else RES=0; fi
check "усечённая лента: классификации нет" "$RES"

# --- Fail-closed входы: отсутствующий файл, битый JSON ленты ------------
OUT="$(UWUWU_SWEEP_LSREMOTE_FILE="$WORK/no-such-file.txt" UWUWU_SWEEP_PRS_FILE="$WORK/prs.json" bash "$SCRIPT" 2>&1)"
RC=$?
if [ $RC -ne 0 ]; then RES=0; else RES=1; fi
check "отсутствующий ls-remote файл: стоп с ошибкой" "$RES"
grep -q "ОШИБКА" <<<"$OUT"; check "отсутствующий ls-remote файл: громкое сообщение" "$?"
if grep -q "веток work/\*: 0" <<<"$OUT"; then RES=1; else RES=0; fi
check "отсутствующий ls-remote файл: нет ложного «0 веток»" "$RES"

STUB2="$WORK/bin2"; mkdir -p "$STUB2"
printf '#!/usr/bin/env bash\necho "this is not json"\n' > "$STUB2/gh"; chmod +x "$STUB2/gh"
OUT="$(PATH="$STUB2:$PATH" UWUWU_SWEEP_LSREMOTE_FILE="$WORK/lsr.txt" bash "$SCRIPT" 2>&1)"
RC=$?
if [ $RC -ne 0 ]; then RES=0; else RES=1; fi
check "битая JSON-лента: стоп с ошибкой" "$RES"
grep -q "не парсится как JSON" <<<"$OUT"; check "битая JSON-лента: названа причина, а не потолок лимита" "$?"

# --- Apply: локальный bare origin ---------------------------------------
make_remote() { # $1 — имя; печатает путь клона
  local dir="$WORK/$1"
  mkdir -p "$dir"
  git init -q --bare "$dir/origin.git"
  git init -q -b master "$dir/clone"
  git -C "$dir/clone" remote add origin "$dir/origin.git"
  git -C "$dir/clone" config user.email t@t; git -C "$dir/clone" config user.name t
  echo x > "$dir/clone/f"; git -C "$dir/clone" add f
  git -C "$dir/clone" commit -qm init
  git -C "$dir/clone" push -q origin master
  echo "$dir/clone"
}

# Успешный apply: один CANDIDATE удаляется, DIVERGED остаётся.
CLONE="$(make_remote apply-ok)"
git -C "$CLONE" branch work/cand
git -C "$CLONE" branch work/diverged
git -C "$CLONE" push -q origin work/cand work/diverged
TIP_CAND="$(git -C "$CLONE" rev-parse work/cand)"
TIP_DIV="$(git -C "$CLONE" rev-parse work/diverged)"
printf '%s refs/heads/work/cand\n%s refs/heads/work/diverged\n' "$TIP_CAND" "$TIP_DIV" > "$WORK/lsr2.txt"
cat > "$WORK/prs2.json" <<EOF
[
 {"number": 10, "state": "MERGED", "headRefName": "work/cand", "headRefOid": "$TIP_CAND", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"},
 {"number": 11, "state": "MERGED", "headRefName": "work/diverged", "headRefOid": "$(mk_sha different)", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"}
]
EOF
(cd "$CLONE" && UWUWU_SWEEP_LSREMOTE_FILE="$WORK/lsr2.txt" UWUWU_SWEEP_PRS_FILE="$WORK/prs2.json" bash "$SCRIPT" --apply > "$WORK/apply-ok.log" 2>&1)
RC=$?
check "apply успешный: exit 0" "$RC"
if grep -q . < <(git -C "$CLONE" ls-remote --heads origin 'work/cand'); then RES=1; else RES=0; fi
check "apply успешный: CANDIDATE удалён с origin" "$RES"
grep -q 'refs/heads/work/diverged' < <(git -C "$CLONE" ls-remote --heads origin 'work/diverged'); check "apply успешный: DIVERGED остался" "$?"

# Пропуск батча: перепроверка видит другой tip — пуша нет, ветка цела.
CLONE2="$(make_remote apply-skip)"
git -C "$CLONE2" branch work/cand
git -C "$CLONE2" push -q origin work/cand
TIP2="$(git -C "$CLONE2" rev-parse work/cand)"
printf '%s refs/heads/work/cand\n' "$TIP2" > "$WORK/lsr3.txt"
printf '%s refs/heads/work/cand\n' "$(mk_sha moved)" > "$WORK/lsr3-check.txt"
cat > "$WORK/prs3.json" <<EOF
[
 {"number": 10, "state": "MERGED", "headRefName": "work/cand", "headRefOid": "$TIP2", "baseRefName": "master", "mergedAt": "2026-01-01T00:00:00Z"}
]
EOF
(cd "$CLONE2" && UWUWU_SWEEP_LSREMOTE_FILE="$WORK/lsr3.txt" UWUWU_SWEEP_LSREMOTE_FILE2="$WORK/lsr3-check.txt" UWUWU_SWEEP_PRS_FILE="$WORK/prs3.json" bash "$SCRIPT" --apply > "$WORK/apply-skip.log" 2>&1)
RC=$?
check "apply-пропуск: exit 0" "$RC"
grep -q "БАТЧ ПРОПУЩЕН" "$WORK/apply-skip.log"; check "apply-пропуск: батч назван пропущенным" "$?"
grep -q 'refs/heads/work/cand' < <(git -C "$CLONE2" ls-remote --heads origin 'work/cand'); check "apply-пропуск: ветка цела на origin" "$?"

if [ "$FAILURES" -gt 0 ]; then
  echo "ИТОГО: провалов $FAILURES"
  exit 1
fi
echo "ИТОГО: все проверки пройдены"

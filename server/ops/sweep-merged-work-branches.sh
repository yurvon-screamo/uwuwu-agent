#!/usr/bin/env bash
# sweep-merged-work-branches.sh — свип смерженных remote-веток work/*
# на origin репозитория uwuwu-agent (uwuwu#2541).
#
# Классификация ветки — первое совпадение в порядке проверки:
#   OPEN_HEAD   — есть OPEN PR (включая draft) с head, равным ветке
#   OPEN_BASE   — ветка равна baseRefName любого OPEN PR
#   CLOSED      — MERGED нет, закрытый PR есть
#   NOPR        — PR по ветке нет вообще
#   DIVERGED    — MERGED есть, но tip не равен headRefOid наибольшего
#                 по номеру смерженного PR с этим head
#   CANDIDATE   — MERGED есть и tip равен (единственный бакет удаления)
#
# Дефолт — dry-run: мутаций нет, счётчики и списки в stdout.
# --apply: удаление CANDIDATE командами git push origin --delete
# батчами по 25. Перед каждым батчем — свежий ls-remote и сверка tip
# всего батча с планом; несовпадение пропускает батч целиком (поименно
# в отчёт), ошибка push останавливает apply. Ветки вне work/* и чужие
# репозитории не трогаются никогда.
#
# Живая лента: растущий лимит (1000, удвоение), пока число PR строго
# меньше лимита; равенство означает возможное усечение — стоп без
# классификации.
#
# Швы фикстуры (тест sweep-merged-work-branches.test.sh):
#   UWUWU_SWEEP_LSREMOTE_FILE  — текст ls-remote из файла
#   UWUWU_SWEEP_LSREMOTE_FILE2 — источник перепроверки в --apply
#                                (пуст — тот же, что основной)
#   UWUWU_SWEEP_PRS_FILE       — JSON-лента PR из файла
#   UWUWU_SWEEP_REPO           — репозиторий живой ленты
set -uo pipefail

REPO="${UWUWU_SWEEP_REPO:-yurvon-screamo/uwuwu-agent}"
APPLY=0
[ "${1:-}" = "--apply" ] && APPLY=1
BATCH_SIZE=25

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
LSR="$WORK/lsremote.txt"
LSR2="$WORK/lsremote-check.txt"
PRS="$WORK/prs.json"
CAND="$WORK/candidates.tsv"

read_lsremote() { # $1 — файл назначения; $2 — env-файл источника или пуст
  if [ -n "$2" ]; then
    cat "$2" > "$1" || { echo "ОШИБКА: ls-remote фикстуры не читается: $2" >&2; return 1; }
  else
    git ls-remote --heads origin 'work/*' > "$1" || { echo "ОШИБКА: git ls-remote упал, стоп до классификации" >&2; return 1; }
  fi
}

read_lsremote "$LSR" "${UWUWU_SWEEP_LSREMOTE_FILE:-}" || exit 1

if [ -n "${UWUWU_SWEEP_PRS_FILE:-}" ]; then
  cat "${UWUWU_SWEEP_PRS_FILE}" > "$PRS"
else
  LIMIT=1000
  while :; do
    gh pr list --state all --limit "$LIMIT" \
      --json number,state,headRefName,headRefOid,baseRefName,mergedAt \
      --repo "$REPO" > "$PRS" || exit 1
    COUNT="$(python3 -c 'import json,sys; print(len(json.load(sys.stdin)))' < "$PRS")" || { echo "ОШИБКА: PR-лента не парсится как JSON (лимит $LIMIT), стоп без классификации" >&2; exit 1; }
    case "$COUNT" in
      ''|*[!0-9]*) echo "ОШИБКА: счётчик PR-ленты не число ('$COUNT'), стоп без классификации" >&2; exit 1 ;;
    esac
    if [ "$COUNT" -lt "$LIMIT" ]; then break; fi
    LIMIT=$((LIMIT * 2))
    if [ "$LIMIT" -gt 100000 ]; then
      echo "ОШИБКА: PR-лента не помещается в выборку (лимит $LIMIT), стоп без классификации" >&2
      exit 1
    fi
  done
fi

# Классификатор: печатает сводку и списки; кандидатов — TSV в $CAND.
python3 - "$LSR" "$PRS" "$CAND" <<'PYEOF'
import json, sys
from collections import defaultdict

lsr_path, prs_path, cand_path = sys.argv[1], sys.argv[2], sys.argv[3]

branches = {}  # ветка -> tip
for line in open(lsr_path):
    parts = line.split()
    if len(parts) == 2 and parts[1].startswith("refs/heads/work/"):
        branches[parts[1][len("refs/heads/"):]] = parts[0]

prs = json.load(open(prs_path))
open_head = {p["headRefName"] for p in prs if p["state"] == "OPEN"}
open_base = {p["baseRefName"] for p in prs if p["state"] == "OPEN"}
by_head = defaultdict(list)
for p in prs:
    by_head[p["headRefName"]].append(p)

buckets = defaultdict(list)
for b in sorted(branches):
    lst = by_head.get(b, [])
    merged = [p for p in lst if p["state"] == "MERGED"]
    if b in open_head:
        buckets["OPEN_HEAD"].append(b)
    elif b in open_base:
        buckets["OPEN_BASE"].append(b)
    elif not merged:
        buckets["CLOSED" if lst else "NOPR"].append(b)
    else:
        last = max(merged, key=lambda p: p["number"])
        if branches[b] != last["headRefOid"]:
            buckets["DIVERGED"].append(b)
        else:
            buckets["CANDIDATE"].append((b, branches[b], last["number"]))

print(f"веток work/*: {len(branches)}")
for name in ("OPEN_HEAD", "OPEN_BASE", "CLOSED", "NOPR", "DIVERGED"):
    items = buckets.get(name, [])
    print(f"{name}: {len(items)}")
    for b in items:
        print(f"  {b}")
cands = buckets.get("CANDIDATE", [])
print(f"CANDIDATE: {len(cands)}")
with open(cand_path, "w") as fh:
    for b, tip, num in cands:
        fh.write(f"{b}\t{tip}\t{num}\n")
        print(f"  {b} tip={tip} pr={num}")
PYEOF
classify_rc=$?
[ "$classify_rc" -eq 0 ] || exit "$classify_rc"

if [ "$APPLY" -eq 0 ]; then
  echo "dry-run: мутаций нет (для удаления: --apply)"
  exit 0
fi

check_src="${UWUWU_SWEEP_LSREMOTE_FILE2:-${UWUWU_SWEEP_LSREMOTE_FILE:-}}"
mapfile -t CAND_LINES < "$CAND"
TOTAL=${#CAND_LINES[@]}
echo "apply: кандидатов $TOTAL, батчи по $BATCH_SIZE"
DELETED=0
SKIPPED=0
for ((start = 0; start < TOTAL; start += BATCH_SIZE)); do
  BATCH=("${CAND_LINES[@]:start:BATCH_SIZE}")
  read_lsremote "$LSR2" "$check_src" || { echo "ОШИБКА: перепроверка ls-remote упала, apply остановлен (удалено $DELETED)" >&2; exit 1; }
  NAMES=()
  MISMATCH=""
  for row in "${BATCH[@]}"; do
    IFS=$'\t' read -r BR TIP _NUM <<< "$row"
    NAMES+=("$BR")
    ACTUAL="$(awk -v r="refs/heads/$BR" '$2 == r {print $1}' "$LSR2")"
    if [ "$ACTUAL" != "$TIP" ]; then
      MISMATCH="$MISMATCH $BR(plan=$TIP,origin=${ACTUAL:-нет})"
    fi
  done
  if [ -n "$MISMATCH" ]; then
    echo "БАТЧ ПРОПУЩЕН (tip не совпал):$MISMATCH"
    SKIPPED=$((SKIPPED + ${#BATCH[@]}))
    continue
  fi
  if ! git push origin --delete "${NAMES[@]}"; then
    echo "ОШИБКА push батча (${NAMES[*]}), apply остановлен; удалено до этого: $DELETED; пропущено батчей-веток: $SKIPPED" >&2
    exit 1
  fi
  DELETED=$((DELETED + ${#BATCH[@]}))
  echo "удалён батч: ${#BATCH[@]} веток (всего удалено $DELETED)"
done
echo "apply завершён: удалено $DELETED, пропущено веток $SKIPPED"

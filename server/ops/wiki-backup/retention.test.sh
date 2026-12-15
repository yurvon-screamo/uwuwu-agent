#!/usr/bin/env bash
# Юнит-тест плана ретеншена бэкапа (uwuwu#2276, D4) без сети и БД:
# backup.sh при source отдаёт plan_retention, тест пинит пары,
# предохранитель трёх пар, сиротские сайдкары и нетронутость чужих ключей.
set -euo pipefail

cd "$(dirname "$0")"
# shellcheck disable=SC1091
source ./backup.sh

PREFIX="backups/uwuwu-pg/"
NOW=$(date -u -d '2026-12-15 12:00:00 UTC' +%s)
DAYS=30

fail_count=0
check() { # имя_кейса ожидаемое фактическое
  if [ "$2" = "$3" ]; then
    printf 'ok %s\n' "$1"
  else
    printf 'FAIL %s\n  expect:%s\n  actual:%s\n' "$1" "$2" "$3" >&2
    fail_count=$((fail_count + 1))
  fi
}

# Пары: пять старых (01-05.11), три свежих (13-15.12), сиротский старый
# meta-only (06.11), аварийный ключ, чужой префикс, проба.
keys=$(cat <<EOF
backups/uwuwu-pg/uwuwu-pg-20261101T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261101T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261102T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261102T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261103T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261103T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261104T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261104T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261105T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261105T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261106T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261213T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261213T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261214T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261214T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261215T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261215T031500Z.meta.json
backups/uwuwu-pg/emergency-20261101T000000Z.dump
blobs/uwuwu/2276/someone-else.bin
backups/uwuwu-pg/probe-2276.txt
EOF
)

plan=$(printf '%s\n' "$keys" | plan_retention "$PREFIX" "$NOW" "$DAYS" | sort)
expected=$(cat <<EOF
backups/uwuwu-pg/uwuwu-pg-20261101T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261101T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261102T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261102T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261103T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261103T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261104T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261104T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261105T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261105T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20261106T031500Z.meta.json
EOF
)
check "старые пары и сирота снесены целиком" "$expected" "$plan"

# Предохранитель: все пары старше окна, но три новейшие остаются.
old_keys=$(cat <<EOF
backups/uwuwu-pg/uwuwu-pg-20260101T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20260101T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20260102T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20260102T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20260103T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20260103T031500Z.meta.json
backups/uwuwu-pg/uwuwu-pg-20260104T031500Z.dump
EOF
)
plan_old=$(printf '%s\n' "$old_keys" | plan_retention "$PREFIX" "$NOW" "$DAYS" | sort)
check "предохранитель трёх пар" \
  "backups/uwuwu-pg/uwuwu-pg-20260101T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20260101T031500Z.meta.json" "$plan_old"

# Граница окна: паре ровно 30 дней — ещё внутри окна, не удаляется.
edge_keys="backups/uwuwu-pg/uwuwu-pg-20261115T120000Z.dump
backups/uwuwu-pg/uwuwu-pg-20261213T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261214T031500Z.dump
backups/uwuwu-pg/uwuwu-pg-20261215T031500Z.dump"
plan_edge=$(printf '%s\n' "$edge_keys" | plan_retention "$PREFIX" "$NOW" "$DAYS")
check "граница окна не сносится" "" "$plan_edge"

# Пустой вход — пустой выход, без паники.
plan_empty=$(printf '' | plan_retention "$PREFIX" "$NOW" "$DAYS")
check "пустой список" "" "$plan_empty"

if [ "$fail_count" -gt 0 ]; then
  printf 'retention.test: %s FAIL\n' "$fail_count" >&2
  exit 1
fi
printf 'retention.test: ok\n'

#!/usr/bin/env bash
# Регулярный бэкап PostgreSQL uwuwu (uwuwu#2276): pg_dump custom-форматом
# всей базы в blob-S3 (Tigris), данные search_chunks/search_meta не кладутся.
# Контракт — тело задачи #2276, решения D1-D6. Сбой громкий: ненулевой
# выход + best-effort backup.last_error в db_meta; молчаливого пропуска нет.
set -euo pipefail

log() { printf 'backup: %s\n' "$*" >&2; }

# Чистый план ретеншена: stdin — ключи бакета построчно; stdout — ключи
# к удалению. Единица — пара дамп+.meta.json по timestamp-ядру; сиротский
# ключ пары делится с ней. Ключи вне шаблона (включая emergency-*) не
# трогаются никогда. Всегда остаются не меньше трёх новейших пар.
# Аргументы: ПРЕФИКС СЕЙЧАС_EPOCH ДНЕЙ_ОКНА
plan_retention() {
  local prefix="$1" now_epoch="$2" days="$3"
  local cutoff=$((now_epoch - days * 86400))
  local re="^${prefix}uwuwu-pg-([0-9]{8}T[0-9]{6}Z)\\.(dump|meta\\.json)$"
  declare -A pair_keys=()
  local key
  while IFS= read -r key; do
    [ -n "$key" ] || continue
    if [[ "$key" =~ $re ]]; then
      local core="${BASH_REMATCH[1]}"
      pair_keys["$core"]+=$'\n'"$key"
    fi
  done
  [ "${#pair_keys[@]}" -gt 0 ] || return 0
  local idx=0 core
  while IFS= read -r core; do
    idx=$((idx + 1))
    [ "$idx" -le 3 ] && continue
    local iso="${core:0:4}-${core:4:2}-${core:6:2} ${core:9:2}:${core:11:2}:${core:13:2} UTC"
    local ep
    if ! ep=$(date -u -d "$iso" +%s 2>/dev/null); then
      log "retention: не разобрал дату ядра $core — пару не трогаю"
      continue
    fi
    if [ "$ep" -lt "$cutoff" ]; then
      local k
      while IFS= read -r k; do
        [ -n "$k" ] && printf '%s\n' "$k"
      done <<<"${pair_keys["$core"]}"
    fi
  done < <(printf '%s\n' "${!pair_keys[@]}" | sort -r)
}

# ---------- ниже только main-путь; при source тест берёт plan_retention ----------

snap_pid=""
tmpdir=""

cleanup() {
  if [ -n "$snap_pid" ]; then
    kill "$snap_pid" >/dev/null 2>&1 || true
  fi
  [ -n "$tmpdir" ] && rm -rf "$tmpdir"
}

meta_fail() {
  # best-effort: БД может быть мертва — тогда носитель только failed-run.
  # SQL идёт через stdin: psql -c переменные :'e' не интерполирует
  # (пин тестера #2276: -c-форма никогда не писала last_error).
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -q -v e="$1" >/dev/null 2>&1 <<'SQL' || log "meta_fail: db_meta недоступна, только failed-run"
insert into db_meta(key,value) values('backup.last_error',:'e') on conflict(key) do update set value=excluded.value;
SQL
}

fail() {
  log "FAIL: $*"
  meta_fail "$*"
  cleanup
  exit 1
}

require_env() {
  local missing=() v
  for v in DATABASE_URL UWUWU_S3_ENDPOINT UWUWU_S3_REGION UWUWU_S3_BUCKET \
           UWUWU_S3_ACCESS_KEY UWUWU_S3_SECRET; do
    [ -n "${!v:-}" ] || missing+=("$v")
  done
  if [ "${#missing[@]}" -gt 0 ]; then
    printf 'backup: отсутствуют обязательные env: %s\n' "${missing[*]}" >&2
    exit 2
  fi
}

# VirtualHost-адресация blob-канала (s3.rs, UrlStyle::VirtualHost):
# scheme://bucket.host/key. Path-style — только для локальных стабов.
build_base_url() {
  local ep="${UWUWU_S3_ENDPOINT%/}"
  local scheme="https" rest="$ep"
  case "$rest" in
    *://*) scheme="${rest%%://*}"; rest="${rest#*://}" ;;
  esac
  case "$rest" in
    "${UWUWU_S3_BUCKET}."*) printf '%s://%s' "$scheme" "$rest" ;;
    localhost*|127.*|"[::1]"*) printf '%s://%s/%s' "$scheme" "$rest" "$UWUWU_S3_BUCKET" ;;
    *) printf '%s://%s.%s' "$scheme" "$UWUWU_S3_BUCKET" "$rest" ;;
  esac
}

s3_curl() {
  curl -sS --aws-sigv4 "aws:amz:${UWUWU_S3_REGION}:s3" \
    --user "${UWUWU_S3_ACCESS_KEY}:${UWUWU_S3_SECRET}" \
    -H 'x-amz-content-sha256: UNSIGNED-PAYLOAD' "$@"
}

s3_put() { # локальный_файл ключ content-type
  s3_curl --fail-with-body -X PUT -H "Content-Type: $3" \
    --data-binary "@$1" "${BASE_URL}/$2"
}

s3_delete() { # ключ
  s3_curl --fail-with-body -X DELETE "${BASE_URL}/$1"
}

# Список ключей префикса (ListObjectsV2, XML): ключи построчно в stdout.
s3_list_keys() {
  local token="" xml="$tmpdir/list.xml"
  while :; do
    local enc_prefix url
    enc_prefix=$(printf '%s' "${PREFIX}/" | jq -Rjc '@uri')
    url="${BASE_URL}/?list-type=2&prefix=${enc_prefix}"
    if [ -n "$token" ]; then
      url="${url}&continuation-token=$(printf '%s' "$token" | jq -Rjc '@uri')"
    fi
    s3_curl --fail-with-body "$url" -o "$xml"
    grep -o '<Key>[^<]*</Key>' "$xml" | sed -e 's/<[^>]*>//g' || true
    if grep -q '<IsTruncated>true</IsTruncated>' "$xml"; then
      token=$(grep -o '<NextContinuationToken>[^<]*</NextContinuationToken>' "$xml" | sed -e 's/<[^>]*>//g' | head -n 1)
      [ -n "$token" ] || fail "S3 LIST: IsTruncated без NextContinuationToken"
    else
      break
    fi
  done
}

# Счётчики тем же снимком, что и дамп (D3): REPEATABLE READ транзакция
# экспортирует снимок, pg_dump идёт с --snapshot. Печатает: СНИМОК
# wiki_docs wiki_doc_revisions tasks — в глобалы SNAPSHOT CNT_WIKI CNT_REV CNT_TASKS.
open_snapshot() {
  coproc SNAPPSQL { psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -At; }
  snap_pid="${SNAPPSQL_PID}"
  printf 'BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ;\nSELECT pg_export_snapshot();\n' >&"${SNAPPSQL[1]}"
  SNAPSHOT=""
  local line=""
  while IFS= read -r -t 30 -u "${SNAPPSQL[0]}" line; do
    if [[ "$line" =~ ^[0-9A-Fa-f]+-[0-9A-Fa-f]+-[0-9A-Fa-f]+$ ]]; then
      SNAPSHOT="$line"; break
    fi
  done
  [ -n "$SNAPSHOT" ] || fail "не получил снимок от pg_export_snapshot (строка: ${line:-пусто})"
  printf "SELECT (SELECT count(*) FROM wiki_docs)||','||(SELECT count(*) FROM wiki_doc_revisions)||','||(SELECT count(*) FROM tasks);\n" >&"${SNAPPSQL[1]}"
  local counts=""
  while IFS= read -r -t 60 -u "${SNAPPSQL[0]}" line; do
    if [[ "$line" =~ ^[0-9]+,[0-9]+,[0-9]+$ ]]; then counts="$line"; break; fi
  done
  [ -n "$counts" ] || fail "не получил счётчики в снимке (строка: ${line:-пусто})"
  IFS=',' read -r CNT_WIKI CNT_REV CNT_TASKS <<<"$counts"
  case "$CNT_WIKI$CNT_REV$CNT_TASKS" in
    *[!0-9]*) fail "счётчики не числа: $counts" ;;
  esac
}

close_snapshot() {
  if [ -n "$snap_pid" ]; then
    { printf 'COMMIT;\n' >&"${SNAPPSQL[1]}"; } 2>/dev/null || true
    kill "$snap_pid" >/dev/null 2>&1 || true
    snap_pid=""
  fi
}

main() {
  require_env
  PREFIX="${BACKUP_PREFIX:-backups/uwuwu-pg}"
  PREFIX="${PREFIX%/}"
  RETENTION_DAYS="${BACKUP_RETENTION_DAYS:-30}"
  case "$RETENTION_DAYS" in
    (*[!0-9]*|'') printf 'backup: BACKUP_RETENTION_DAYS должно быть числом: %s\n' "$RETENTION_DAYS" >&2; exit 2 ;;
  esac
  [ "$RETENTION_DAYS" -gt 0 ] || { printf 'backup: BACKUP_RETENTION_DAYS должно быть > 0\n' >&2; exit 2; }

  BASE_URL=$(build_base_url)
  tmpdir=$(mktemp -d)
  trap cleanup EXIT

  command -v pg_dump >/dev/null || fail "нет pg_dump в образе"
  command -v psql >/dev/null || fail "нет psql в образе"
  command -v jq >/dev/null || fail "нет jq в образе"
  command -v curl >/dev/null || fail "нет curl в образе"

  local stamp key meta_key dump meta now_iso
  stamp=$(date -u +%Y%m%dT%H%M%SZ)
  now_iso=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  key="${PREFIX}/uwuwu-pg-${stamp}.dump"
  meta_key="${PREFIX}/uwuwu-pg-${stamp}.meta.json"
  dump="$tmpdir/backup.dump"
  meta="$tmpdir/backup.meta.json"

  CNT_WIKI="" CNT_REV="" CNT_TASKS="" SNAPSHOT=""
  open_snapshot || fail "снимок/счётчики не поднялись"
  log "snapshot=$SNAPSHOT wiki_docs=$CNT_WIKI wiki_doc_revisions=$CNT_REV tasks=$CNT_TASKS"

  if ! pg_dump "$DATABASE_URL" --snapshot="$SNAPSHOT" -Fc \
      --exclude-table-data=search_chunks --exclude-table-data=search_meta \
      -f "$dump" 2>"$tmpdir/pg_dump.err"; then
    local err
    err=$(tail -n 3 "$tmpdir/pg_dump.err" | tr '\n' ' ')
    close_snapshot
    fail "pg_dump failed: $err"
  fi
  close_snapshot

  [ -s "$dump" ] || fail "pg_dump дал пустой файл"
  local bytes sha ver
  bytes=$(stat -c %s "$dump")
  sha=$(sha256sum "$dump" | awk '{print $1}')
  ver=$(pg_dump --version | awk '{print $3}')

  jq -n --arg created_at "$now_iso" --arg pg_dump_version "$ver" \
    --arg key "$key" --argjson bytes "$bytes" --arg sha256 "$sha" \
    --argjson wiki_docs "$CNT_WIKI" --argjson wiki_doc_revisions "$CNT_REV" \
    --argjson tasks "$CNT_TASKS" \
    '{created_at:$created_at, pg_dump_version:$pg_dump_version, key:$key,
      bytes:$bytes, sha256:$sha256,
      counts:{wiki_docs:$wiki_docs, wiki_doc_revisions:$wiki_doc_revisions, tasks:$tasks}}' \
    >"$meta" || fail "jq не собрал meta.json"

  s3_put "$dump" "$key" 'application/octet-stream' || fail "PUT дампа не удался: $key"
  log "uploaded $key bytes=$bytes sha256=$sha"
  s3_put "$meta" "$meta_key" 'application/json' || fail "PUT meta не удался: $meta_key"

  # Ретеншен тем же проходом (D4)
  local now_epoch
  now_epoch=$(date -u +%s)
  if s3_list_keys >"$tmpdir/keys.txt" 2>"$tmpdir/list.err"; then
    local del
    while IFS= read -r del; do
      [ -n "$del" ] || continue
      s3_delete "$del" || fail "retention: DELETE не удался: $del"
      log "retention: deleted $del"
    done < <(plan_retention "$PREFIX/" "$now_epoch" "$RETENTION_DAYS" <"$tmpdir/keys.txt")
  else
    fail "retention: S3 LIST не удался: $(tail -n 2 "$tmpdir/list.err" | tr '\n' ' ')"
  fi

  # Успех в db_meta — последним (D5); свежесть видна там и в бакете
  local last_ok esc_key
  esc_key=$(printf '%s' "$key" | sed "s/'/''/g")
  last_ok="$now_iso"
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -q <<SQL || fail "db_meta: запись успеха не удалась"
insert into db_meta(key,value) values('backup.last_ok','${last_ok}'),('backup.last_key','${esc_key}'),('backup.last_bytes','${bytes}')
on conflict(key) do update set value=excluded.value;
SQL
  log "OK key=$key bytes=$bytes wiki_docs=$CNT_WIKI wiki_doc_revisions=$CNT_REV tasks=$CNT_TASKS"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi

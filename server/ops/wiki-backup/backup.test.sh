#!/usr/bin/env bash
# Юнит-тесты контрактов backup.sh (uwuwu#2276) без сети и БД:
# build_base_url, require_env, валидация BACKUP_RETENTION_DAYS,
# meta_fail/backup.last_error при живой БД — пин бага тестера 2276:
# psql -c НЕ интерполирует :'var' (интерполяция — только stdin/файл),
# поэтому старая meta_fail через -c:'e' никогда не писала last_error.
# Стаб psql повторяет эту семантику буквально; s3_list_keys — на стабе curl.
set -euo pipefail

cd "$(dirname "$0")"
# shellcheck disable=SC1091
source ./backup.sh

fail_count=0
check() { # имя_кейса ожидаемое фактическое
  if [ "$2" = "$3" ]; then
    printf 'ok %s\n' "$1"
  else
    printf 'FAIL %s\n  expect: %s\n  actual: %s\n' "$1" "$2" "$3" >&2
    fail_count=$((fail_count + 1))
  fi
}

stubdir=$(mktemp -d)
trap 'rm -rf "$stubdir"' EXIT

# --- стаб psql: -c без интерполяции :'var' (как живой psql), stdin — с ней.
cat >"$stubdir/psql" <<'STUB'
#!/usr/bin/env bash
log="${PSQL_STUB_LOG:?PSQL_STUB_LOG не задан}"
[ "${PSQL_STUB_FAIL:-}" = "1" ] && { echo "psql stub: fail mode" >&2; exit 1; }
cmd="" evar="" prev=""
for a in "$@"; do
  [ "$prev" = "-c" ] && cmd="$a"
  case "$prev" in -v) case "$a" in e=*) evar="${a#e=}" ;; esac ;; esac
  prev="$a"
done
if [ -n "$cmd" ]; then
  case "$cmd" in
    *":'"*|*":$"*)
      echo 'ERROR: syntax error at or near ":"' >&2
      exit 1 ;;
  esac
  printf 'C %s\n' "$cmd" >>"$log"
  exit 0
fi
input=$(cat)
# Живой psql :'e' экранирует кавычку удвоением — стаб повторяет буквально,
# иначе ручная интерполяция '$1' в meta_fail проходила бы зелёно (Common ревью).
evar_esc=$(printf '%s' "$evar" | sed "s/'/''/g")
needle=":'e'"
repl="'$evar_esc'"
input="${input//$needle/$repl}"
printf 'STDIN %s\n' "$input" >>"$log"
STUB
chmod +x "$stubdir/psql"

# --- стаб curl для s3_list_keys: пишет canned XML в файл после -o.
cat >"$stubdir/curl" <<'STUB'
#!/usr/bin/env bash
out="" prev=""
for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; prev="$a"; done
[ -n "$out" ] || { echo "curl stub: нет -o" >&2; exit 9; }
printf '%s' "${CURL_STUB_XML:-<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>}" >"$out"
STUB
chmod +x "$stubdir/curl"
export PATH="$stubdir:$PATH"

# --- build_base_url: VirtualHost для Tigris, path-style только для локальных.
export UWUWU_S3_BUCKET=bkt UWUWU_S3_REGION=us-east-1
export DATABASE_URL='postgresql://u:p@h:5432/db'
export UWUWU_S3_ACCESS_KEY=ak UWUWU_S3_SECRET=sk UWUWU_S3_ENDPOINT='https://fly.example.dev'
base_case() { # endpoint ожидаемый_результат
  local got
  got=$(UWUWU_S3_ENDPOINT="$1" build_base_url)
  check "build_base_url $1" "$2" "$got"
}
base_case 'https://fly.example.dev' 'https://bkt.fly.example.dev'
base_case 'https://fly.example.dev/' 'https://bkt.fly.example.dev'
base_case 'https://bkt.fly.example.dev' 'https://bkt.fly.example.dev'
base_case 'fly.example.dev' 'https://bkt.fly.example.dev'
base_case 'http://localhost:9090' 'http://localhost:9090/bkt'
base_case 'http://127.0.0.1:9000' 'http://127.0.0.1:9000/bkt'
base_case 'http://[::1]:9000' 'http://[::1]:9000/bkt'

# --- require_env: все заданы — тишина; без любой из шести — exit 2 и её имя
# (Common+Low ревью тестов: каждая переменная отдельно, имя независимо от порядка).
code=0; out=$( (require_env) 2>&1 ) || code=$?
check "require_env полный набор" "0" "$code"
for v in DATABASE_URL UWUWU_S3_ENDPOINT UWUWU_S3_REGION UWUWU_S3_BUCKET \
         UWUWU_S3_ACCESS_KEY UWUWU_S3_SECRET; do
  code=0; out=$( (unset "$v"; require_env) 2>&1 ) || code=$?
  check "require_env без $v exit" "2" "$code"
  case "$out" in
    *"$v"*) verdict=yes ;;
    *) verdict=no ;;
  esac
  check "require_env без $v называет имя" "yes" "$verdict"
done

# --- BACKUP_RETENTION_DAYS: не-число и ноль — exit 2 до любого действия.
for bad in abc 0 -5 1.5; do
  code=0; out=$( (BACKUP_RETENTION_DAYS="$bad" main) 2>&1 ) || code=$?
  check "retention days=$bad exit" "2" "$code"
done

# --- meta_fail при живой БД пишет backup.last_error (пин бага 2276).
export PSQL_STUB_LOG="$stubdir/psql.log"
: >"$PSQL_STUB_LOG"
meta_fail "PUT дампа не удался: backups/uwuwu-pg/x.dump"
logged=$(cat "$PSQL_STUB_LOG")
case "$logged" in
  *backup.last_error*"PUT дампа не удался"*) verdict=yes ;;
  *) verdict=no ;;
esac
check "meta_fail пишет last_error при живой БД" "yes" "$verdict"

# --- Кавычка в тексте ошибки (реально приходит из tails pg_dump.err):
# живой psql :'e' удваивает кавычку; лог стаба обязан показать удвоенную форму.
# Мутант ручной интерполяции '$1' даёт одинарную кавычку и ломается на живом psql.
: >"$PSQL_STUB_LOG"
meta_fail "it's broken: 'quoted' x"
case "$(cat "$PSQL_STUB_LOG")" in
  *"'it''s broken: ''quoted'' x'"*) verdict=yes ;;
  *) verdict=no ;;
esac
check "meta_fail удваивает кавычку как psql :'e'" "yes" "$verdict"

# --- fail(): exit 1 и last_error записан.
: >"$PSQL_STUB_LOG"
set +e
out=$( (fail "S3 PUT упал") 2>&1 ); code=$?
set -e
check "fail exit" "1" "$code"
case "$(cat "$PSQL_STUB_LOG")" in
  *"S3 PUT упал"*) verdict=yes ;;
  *) verdict=no ;;
esac
check "fail пишет last_error" "yes" "$verdict"

# --- БД мертва (стаб всегда падает): fail всё равно exit 1 и громкий.
set +e
out=$( (PSQL_STUB_FAIL=1 fail "мёртвая БД") 2>&1 ); code=$?
set -e
check "fail при мёртвой БД exit" "1" "$code"
case "$out" in *FAIL*мёртвая*БД*) verdict=yes ;; *) verdict=no ;; esac
check "fail при мёртвой БД громкий" "yes" "$verdict"

# --- s3_list_keys: ключи из XML построчно; BASE_URL/PREFIX/tmpdir — как в main.
# Глобалы для функций backup.sh (s3_list_keys читает их из окружения скрипта).
# shellcheck disable=SC2034
tmpdir="$stubdir" BASE_URL='http://localhost:9090/bkt' PREFIX='backups/uwuwu-pg'
export CURL_STUB_XML='<ListBucketResult><Contents><Key>backups/uwuwu-pg/a.dump</Key></Contents><Contents><Key>backups/uwuwu-pg/a.meta.json</Key></Contents><IsTruncated>false</IsTruncated></ListBucketResult>'
got=$(s3_list_keys | sort | tr '\n' ' ')
check "s3_list_keys ключи" "backups/uwuwu-pg/a.dump backups/uwuwu-pg/a.meta.json " "$got"

# --- IsTruncated без токена — громкий fail exit 1, не тихий обрыв списка.
export CURL_STUB_XML='<ListBucketResult><Contents><Key>backups/uwuwu-pg/a.dump</Key></Contents><IsTruncated>true</IsTruncated></ListBucketResult>'
set +e
out=$( (s3_list_keys >/dev/null) 2>&1 ); code=$?
set -e
check "s3_list_keys truncated без токена exit" "1" "$code"

if [ "$fail_count" -gt 0 ]; then
  printf 'backup.test: %s FAIL\n' "$fail_count" >&2
  exit 1
fi
printf 'backup.test: ok\n'

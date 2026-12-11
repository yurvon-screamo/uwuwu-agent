#!/usr/bin/env bash
# PG-тесты вики/поиска (uwuwu#2216) против локального pgvector/pgvector:pg18.
# Каждый тест создаёт свою БД на этом инстансе; боевой инстанс не трогается.
# Без аргументов гоняет PG-наборы семантики; аргументы пробрасываются в cargo test.
set -euo pipefail

NAME="uwuwu-pg-test-$$"
PORT=55432
IMAGE="pgvector/pgvector:pg18"

if command -v podman >/dev/null 2>&1 && podman info >/dev/null 2>&1; then
  ENGINE=podman
elif command -v docker >/dev/null 2>&1; then
  ENGINE=docker
else
  echo "pg-test.sh: нужен podman или docker" >&2
  exit 2
fi

cleanup() {
  "$ENGINE" rm -f "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT

"$ENGINE" run -d --name "$NAME" -e POSTGRES_PASSWORD=testpass"123" \
  -p "127.0.0.1:$PORT:5432" "$IMAGE" >/dev/null

# Ждём готовности: pg_isready внутри контейнера (клиента на хосте может не быть).
for _ in $(seq 1 60); do
  if "$ENGINE" exec "$NAME" pg_isready -U postgres >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
"$ENGINE" exec "$NAME" pg_isready -U postgres >/dev/null

export TEST_DATABASE_URL="postgres://postgres:testpass123@127.0.0.1:$PORT/postgres"
cd "$(dirname "$0")/.."
if [ "$#" -eq 0 ]; then
  cargo test --test semantic_contract --test semantic_slug_escape --test semantic_fts_honesty --test wiki_pg_contract --test migrations_matrix --test wiki_route_pg
else
  cargo test "$@"
fi

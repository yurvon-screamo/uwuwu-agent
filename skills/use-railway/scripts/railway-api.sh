#!/usr/bin/env bash
# Railway GraphQL API helper
# Usage: railway-api.sh '<graphql-query>' ['<variables-json>']

set -e

SKILL_ID="use-railway"
SKILL_VERSION="${RAILWAY_SKILL_VERSION:-1.2.3}"

export RAILWAY_CALLER="${RAILWAY_CALLER:-skill:${SKILL_ID}@${SKILL_VERSION}}"
export RAILWAY_AGENT_SESSION="${RAILWAY_AGENT_SESSION:-railway-skill-$(date +%s)-$$}"

if ! command -v jq &>/dev/null; then
  echo '{"error": "jq not installed. Install with: brew install jq"}'
  exit 1
fi

if [[ -z "${1:-}" ]]; then
  echo '{"error": "No query provided"}'
  exit 1
fi

# Prefer the CLI's own GraphQL surface (#2665): current CLIs store an
# access/refresh pair instead of user.token and refresh it transparently,
# so a static token read from config goes stale. Delegate when `railway api`
# exists; the curl path below stays as the fallback for older CLIs.
if command -v railway >/dev/null 2>&1 && railway api --help >/dev/null 2>&1; then
  if [[ -n "${2:-}" ]]; then
    exec railway api "$1" --variables "$2"
  fi
  exec railway api "$1"
fi

CONFIG_FILE="$HOME/.railway/config.json"

if [[ ! -f "$CONFIG_FILE" ]]; then
  echo '{"error": "Railway config not found. Run: railway login"}'
  exit 1
fi

# Legacy storage: .token; current storage: .accessToken (token may be null).
TOKEN=$(jq -r '.user.token // .user.accessToken // empty' "$CONFIG_FILE")

if [[ -z "$TOKEN" ]]; then
  echo '{"error": "No Railway token found. Run: railway login"}'
  exit 1
fi

# Build payload with query and optional variables
if [[ -n "$2" ]]; then
  PAYLOAD=$(jq -n --arg q "$1" --argjson v "$2" '{query: $q, variables: $v}')
else
  PAYLOAD=$(jq -n --arg q "$1" '{query: $q}')
fi

HEADERS=(
  -H "Content-Type: application/json"
  -H "X-Railway-Skill-Id: $SKILL_ID"
  -H "X-Railway-Skill-Version: $SKILL_VERSION"
  -H "X-Railway-Agent-Session: $RAILWAY_AGENT_SESSION"
)

# Keep the token and the request body out of argv: /proc/<pid>/cmdline is
# readable by any other local user, so anything passed as an argument leaks on a
# shared host. The bearer goes in through --config on a pipe, the payload on stdin.
printf '%s' "$PAYLOAD" | curl -s https://backboard.railway.com/graphql/v2 \
  "${HEADERS[@]}" \
  --config <(printf 'header = "Authorization: Bearer %s"\n' "$TOKEN") \
  -d @-

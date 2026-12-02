#!/usr/bin/env bash
# Canonical out-of-catalog call to the uwuwu MCP server (task #1852).
#
# Usage:
#   uwu-mcp-call.sh check                     — compare UWUWU_MCP_TOKEN (env) with the token file; exit 0 match / 1 mismatch
#   uwu-mcp-call.sh <tool-name> [args.json]   — tools/call via the official MCP Inspector CLI; tool name may carry
#                                               the Code Mode prefix (uwuwu_task_get -> task_get); args file omitted ->
#                                               read JSON args from stdin, empty object if stdin is a tty.
#
# Inputs (env overrides with defaults — no constants to edit per node):
#   UWUWU_MCP_TOKEN_CONF    token file (default: /home/yurvon/.config/environment.d/uwuwu-mcp.conf)
#   UWUWU_OPENCODE_CONFIG   opencode config with mcp.servers.uwuwu.url (default: ~/uwuwu-agent/opencode.json)
#
# Output: stdout — client JSON; stderr — inspector/bunx progress.
# Exit codes (call mode): 0 ok · 2 input/config error · 3 auth (stale/foreign token — flag the owner) ·
# 5 tool_not_found (name wrong) · other codes pass through from the client.
# The token is read from the source file on every call — the script works while the session env is stale.

set -euo pipefail

TOKEN_CONF="${UWUWU_MCP_TOKEN_CONF:-/home/yurvon/.config/environment.d/uwuwu-mcp.conf}"
OPENCODE_CONFIG="${UWUWU_OPENCODE_CONFIG:-$HOME/uwuwu-agent/opencode.json}"
INSPECTOR_PIN="@modelcontextprotocol/inspector@2.17.0"
MCP_SERVER="uwuwu"

die() { echo "uwu-mcp-call: $*" >&2; exit 2; }

read_token() {
  local line
  line="$(grep '^UWUWU_MCP_TOKEN=' "$TOKEN_CONF")" || die "no UWUWU_MCP_TOKEN line in $TOKEN_CONF"
  line="${line#UWUWU_MCP_TOKEN=}"
  [ -n "$line" ] || die "empty token in $TOKEN_CONF"
  printf '%s' "$line"
}

read_url() {
  node -e '
    const fs = require("fs");
    const cfg = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
    const url = cfg.mcp && cfg.mcp.servers && cfg.mcp.servers.uwuwu && cfg.mcp.servers.uwuwu.url;
    if (!url) { console.error("uwu-mcp-call: no mcp.servers.uwuwu.url in " + process.argv[1]); process.exit(2); }
    process.stdout.write(url);
  ' "$OPENCODE_CONFIG"
}

cmd="${1:-}"
case "$cmd" in
  check)
    env_token="${UWUWU_MCP_TOKEN:-}"
    conf_token="$(read_token)"
    if [ "${env_token:0:12}" = "${conf_token:0:12}" ] && [ -n "$env_token" ]; then
      echo "uwu-mcp-call: token prefixes match (${env_token:0:8}…)"
      exit 0
    fi
    echo "uwu-mcp-call: MISMATCH — env token (${env_token:0:8}…) differs from source file (${conf_token:0:8}…): stale snapshot"
    exit 1
    ;;
  ""|-h|--help)
    sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
esac

tool="$cmd"
tool="${tool#uwuwu_}"   # Code Mode name -> server name
[ -n "$tool" ] || die "empty tool name"

token="$(read_token)"
url="$(read_url)"

args="{}"
if [ -n "${2:-}" ]; then
  [ -f "$2" ] || die "args file not found: $2"
  args="$(cat "$2")"
elif [ ! -t 0 ]; then
  args="$(cat)"
fi
[ -n "$args" ] || args="{}"
node -e 'JSON.parse(process.argv[1])' "$args" 2>/dev/null || die "args are not valid JSON: $args"

exec bunx "$INSPECTOR_PIN" \
  --cli "$url" \
  --transport http \
  --header "Authorization: Bearer $token" \
  --stored-auth-only \
  --method tools/call \
  --tool-name "$tool" \
  --tool-args-json "$args"

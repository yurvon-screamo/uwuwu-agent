#!/usr/bin/env bash
# Canonical out-of-catalog call to the uwuwu MCP server. Run with no args for the full help.
# Contract: read the token from the source file on every call (immune to stale session env);
# the bearer token never appears in argv — it goes into a 0600 session config (--config/--server),
# removed on normal exit and cleaned up after INT/TERM/HUP once the client settles; SIGKILL
# bypasses cleanup — remove ${TMPDIR:-/tmp}/uwu-mcp-call.* manually.

set -euo pipefail

TOKEN_CONF="${UWUWU_MCP_TOKEN_CONF:-/home/operator/.config/environment.d/uwuwu-mcp.conf}"
OPENCODE_CONFIG="${UWUWU_OPENCODE_CONFIG:-$HOME/uwuwu-agent/opencode.json}"
INSPECTOR_PIN="@modelcontextprotocol/inspector@2.17.0"

die() { echo "uwu-mcp-call: $*" >&2; exit 2; }

read_token() {
  [ -f "$TOKEN_CONF" ] || die "token file not found: $TOKEN_CONF"
  [ -r "$TOKEN_CONF" ] || die "token file not readable (check permissions): $TOKEN_CONF"
  local line
  line="$(grep -h '^UWUWU_MCP_TOKEN=' "$TOKEN_CONF" | head -1)" || true
  [ -n "$line" ] || die "no UWUWU_MCP_TOKEN entry in $TOKEN_CONF"
  line="${line#UWUWU_MCP_TOKEN=}"
  [ -n "$line" ] || die "UWUWU_MCP_TOKEN is empty in $TOKEN_CONF"
  printf '%s' "$line"
}

# URL carrier is the opencode config (mcp.servers.uwuwu.url). JSONC tolerated: comments and
# trailing commas outside string values are stripped by a single character walk (values like
# "x // y" or URLs containing "//" survive untouched; plain JSON passes through unchanged).
read_url() {
  [ -f "$OPENCODE_CONFIG" ] || die "opencode config not found: $OPENCODE_CONFIG"
  [ -r "$OPENCODE_CONFIG" ] || die "opencode config not readable (check permissions): $OPENCODE_CONFIG"
  local url
  # single quotes on purpose: the node program must not expand shell-side
  # shellcheck disable=SC2016
  url="$(node -e '
    try {
      const txt = require("fs").readFileSync(process.argv[1], "utf8").replace(/^\uFEFF/, "");
      let out = "";
      let inStr = false;
      for (let i = 0; i < txt.length; i++) {
        const c = txt[i];
        if (inStr) {
          out += c;
          if (c === "\\") { out += txt[i + 1] ?? ""; i++; continue; }
          if (c === "\"") inStr = false;
          continue;
        }
        if (c === "\"") { inStr = true; out += c; continue; }
        if (c === "/" && txt[i + 1] === "/") { while (i < txt.length && txt[i] !== "\n") i++; out += "\n"; continue; }
        if (c === "/" && txt[i + 1] === "*") { i += 2; while (i < txt.length && !(txt[i] === "*" && txt[i + 1] === "/")) i++; i++; continue; }
        if (c === ",") {
          let j = i + 1;
          while (j < txt.length && /\s/.test(txt[j])) j++;
          if (txt[j] === "}" || txt[j] === "]") continue;
        }
        out += c;
      }
      const cfg = JSON.parse(out);
      const url = cfg.mcp && cfg.mcp.servers && cfg.mcp.servers.uwuwu && cfg.mcp.servers.uwuwu.url;
      process.stdout.write(typeof url === "string" && url ? url : "");
    } catch {
      process.stdout.write("");
    }
  ' "$OPENCODE_CONFIG")"
  [ -n "$url" ] || die "cannot read mcp.servers.uwuwu.url from $OPENCODE_CONFIG (file missing, unreadable, invalid JSON/JSONC, or not a config object)"
  printf '%s' "$url"
}

cmd="${1:-}"
case "$cmd" in
  check)
    env_token="${UWUWU_MCP_TOKEN:-}"
    conf_token="$(read_token)"
    if [ -z "$env_token" ]; then
      echo "uwu-mcp-call: UWUWU_MCP_TOKEN is empty in env (terminal chain did not deliver it); source file prefix: ${conf_token:0:8}…"
      exit 1
    fi
    if [ "${env_token:0:12}" = "${conf_token:0:12}" ]; then
      echo "uwu-mcp-call: token prefixes match (${env_token:0:8}…)"
      exit 0
    fi
    echo "uwu-mcp-call: MISMATCH — env token (${env_token:0:8}…) differs from source file (${conf_token:0:8}…): stale snapshot"
    exit 1
    ;;
  ""|-h|--help)
    cat <<'HELP'
uwu-mcp-call — canonical out-of-catalog call to the uwuwu MCP server.

Usage:
  uwu-mcp-call.sh check
      Compare UWUWU_MCP_TOKEN (env) with the token file. Exit 0 = match, 1 = mismatch
      (stale env snapshot — flag the owner, carry transactions through this script).
  uwu-mcp-call.sh <tool-name> [args.json|'{inline json}']
      tools/call via the official MCP Inspector CLI (pinned @2.17.0). The tool name may
      carry the Code Mode prefix (uwuwu_task_get -> task_get). Second argument: a JSON
      file path or an inline JSON object; omitted -> read JSON args from stdin
      (empty object when stdin is a tty).

Inputs (env overrides with defaults — no constants to edit per node):
  UWUWU_MCP_TOKEN_CONF    token file (default: /home/operator/.config/environment.d/uwuwu-mcp.conf)
  UWUWU_OPENCODE_CONFIG   opencode config with mcp.servers.uwuwu.url (default: ~/uwuwu-agent/opencode.json)

Output: stdout — client JSON. stderr — client progress AND error JSON: on exit 5 the last
  stderr line is the class discriminator — {"error":{"code":"tool_not_found"}} = unknown tool
  name; {"error":{"code":"tool_is_error"}} = the tool ran and refused/failed (isError).
Exit codes:
  0  ok
  1  check mismatch (stale env snapshot) — check mode only
  2  input/config error — this script (bad args, missing/unreadable token or url config)
  3  server rejected auth/connection (foreign or stale token — flag the owner) — client passthrough
  5  tool refused — EITHER unknown tool name OR the tool returned an error (isError: validation
     failure, row not found, gate rejection…). The server reports every tool-level refusal
     through isError, and the client maps both to the same code — 5 means "call refused";
     read error.code on stderr for the class.
  other codes pass through from the client.

The token never appears in argv: it goes into a 0600 session config consumed via
--config/--server. Cleanup: removed on normal exit; INT/TERM/HUP are handled after the
client settles (the config is deleted then — a killed call leaves nothing behind);
SIGKILL bypasses cleanup — remove ${TMPDIR:-/tmp}/uwu-mcp-call.* manually.
HELP
    exit 0
    ;;
esac

tool="$cmd"
tool="${tool#uwuwu_}"   # Code Mode name -> server name
[ -n "$tool" ] || die "empty tool name"

token="$(read_token)"
url="$(read_url)"

# Args: file path or inline JSON object (the first shape a model tries), else stdin.
args=""
if [ -n "${2:-}" ]; then
  case "$2" in
    \{*|\[*)
      args="$2"
      ;;
    *)
      [ -f "$2" ] || die "args file not found: $2 (expect a file path or an inline JSON object starting with '{')"
      args="$(cat "$2")"
      ;;
  esac
elif [ ! -t 0 ]; then
  args="$(cat)"
fi
[ -n "$args" ] || args="{}"

# Must parse AND be a JSON object — arrays/scalars are refused here (exit 2), not by the client.
node -e '
  let v;
  try { v = JSON.parse(process.argv[1]); } catch { process.exit(1); }
  if (v === null || typeof v !== "object" || Array.isArray(v)) process.exit(1);
' "$args" || die "args must be a JSON object, got: $(printf '%s' "$args" | head -c 60)"

# Session config with the bearer token: mktemp is 0600; removed on normal exit; INT/TERM/HUP
# are handled after the client settles (bash defers signal traps while waiting on a child).
# SIGKILL is uncatchable — a manual sweep of ${TMPDIR:-/tmp}/uwu-mcp-call.* applies.
session_conf="$(mktemp "${TMPDIR:-/tmp}/uwu-mcp-call.XXXXXX")"
chmod 600 "$session_conf"
# invoked from the traps above, never directly
# shellcheck disable=SC2329
cleanup_conf() { rm -f "$session_conf"; }
trap cleanup_conf EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
trap 'exit 129' HUP
UWU_URL="$url" UWU_TOKEN="$token" node -e '
  const conf = {
    mcpServers: {
      uwuwu: {
        type: "http",
        url: process.env.UWU_URL,
        headers: { Authorization: "Bearer " + process.env.UWU_TOKEN },
      },
    },
  };
  require("fs").writeFileSync(process.argv[1], JSON.stringify(conf, null, 2) + "\n");
' "$session_conf"

rc=0
bunx "$INSPECTOR_PIN" \
  --cli \
  --config "$session_conf" \
  --server uwuwu \
  --stored-auth-only \
  --method tools/call \
  --tool-name "$tool" \
  --tool-args-json "$args" || rc=$?
rm -f "$session_conf"
exit "$rc"

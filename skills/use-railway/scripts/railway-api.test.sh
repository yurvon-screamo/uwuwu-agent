#!/bin/bash
# Tests for railway-api.sh. Run: bash railway-api.test.sh
#
# #2665: current CLIs store accessToken/refreshToken, not user.token, and
# refresh the access token transparently. The helper must therefore
# delegate to `railway api` when the CLI provides it, and only fall back
# to the curl+static-token path on older CLIs (token = .user.token, then
# .user.accessToken). Stubs on PATH record what the helper hands them;
# no request leaves the machine.

scripts_dir=$(cd "$(dirname "$0")" && pwd -P)
helper="$scripts_dir/railway-api.sh"
pass=0
fail=0

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/home/.railway" "$work/bin"

# --- stubs ---------------------------------------------------------------
# railway stub: mode via RAILWAY_STUB_API=ok|missing
cat > "$work/bin/railway" <<'STUB'
#!/bin/bash
if [[ "$1 $2" == "api --help" ]]; then
  [[ "$RAILWAY_STUB_API" == "ok" ]] && exit 0 || exit 1
fi
printf '%s\n' "$@" > "$RAILWAY_STUB_OUT"
echo '{"data":{"shim":true}}'
STUB
chmod +x "$work/bin/railway"

# curl stub: record argv, the --config file contents, and stdin.
cat > "$work/bin/curl" <<'STUB'
#!/bin/bash
out="$CURL_STUB_OUT"
: > "$out.args"
: > "$out.configfiles"
prev=""
for arg in "$@"; do
  printf '%s\n' "$arg" >> "$out.args"
  if [[ "$prev" == "--config" ]]; then
    cat "$arg" >> "$out.configfiles" 2>/dev/null || true
  fi
  prev="$arg"
done
cat > "$out.stdin"
echo '{"data":{"curl":true}}'
STUB
chmod +x "$work/bin/curl"

check() {
  local desc="$1"
  shift
  if "$@"; then
    pass=$((pass + 1))
    printf '  ok       %s\n' "$desc"
  else
    fail=$((fail + 1))
    printf '  FAILED   %s\n' "$desc"
  fi
}

run_helper() {
  # $1 = stub-api mode, $2 = out prefix
  HOME="$work/home" PATH="$work/bin:$PATH" \
    RAILWAY_STUB_API="$1" RAILWAY_STUB_OUT="$2.railway" CURL_STUB_OUT="$2" \
    bash "$helper" 'query { me { id } }' '{"a": 1}' > "$2.stdout"
}

echo "railway-api.sh:"

# --- scenario A: current CLI (railway api present) delegates -------------
jq -n '{user: {token: null, accessToken: "acc-A", refreshToken: "ref-A"}}' \
  > "$work/home/.railway/config.json"
rm -f "$work/a.railway" "$work/a.args"
run_helper ok "$work/a"
check 'shim: prints railway api response'   grep -qF '{"data":{"shim":true}}' "$work/a.stdout"
check 'shim: railway got query+variables'   bash -c 'grep -qxF "query { me { id } }" "$1" && grep -qxF -- "--variables" "$1" && grep -qxF "{\"a\": 1}" "$1"' _ "$work/a.railway"
check 'shim: curl not called'               bash -c '[[ ! -f "$1" ]]' _ "$work/a.args"

# --- scenario B: old CLI, new storage (accessToken only) -----------------
rm -f "$work/b.railway" "$work/b.args" "$work/b.configfiles"
run_helper missing "$work/b"
check 'fallback: prints curl response'      grep -qF '{"data":{"curl":true}}' "$work/b.stdout"
check 'fallback: bearer is accessToken'     grep -qF 'Authorization: Bearer acc-A' "$work/b.configfiles"
check 'fallback: payload on stdin'          bash -c 'jq -e ".query == \"query { me { id } }\" and .variables.a == 1" "$1" >/dev/null' _ "$work/b.stdin"
check 'fallback: token not in argv'         bash -c '! grep -qF "$1" "$2"' _ "acc-A" "$work/b.args"

# --- scenario C: old CLI, legacy storage (.token wins) -------------------
jq -n '{user: {token: "leg-C", accessToken: "acc-C"}}' \
  > "$work/home/.railway/config.json"
rm -f "$work/c.args" "$work/c.configfiles"
run_helper missing "$work/c"
check 'fallback: bearer is .token first'    grep -qF 'Authorization: Bearer leg-C' "$work/c.configfiles"

echo
echo "$pass passed, $fail failed"
[[ "$fail" -eq 0 ]]

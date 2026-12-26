#!/usr/bin/env bash
# Shell-тест скрипта сноса env (#2848): worktree с инициализированным
# сабмодулем обязан сноситься (SWEPT), а трекнутая грязь — DIRTY без
# мутаций; UNTRACKED-кейс и стаб git (plain-отказ always) пинят гейт
# --force; ABSENT/NOREPO/FOREIGN-гарды не задеты.
set -u

SCRIPT="$(cd "$(dirname "$0")" && pwd)/task-env-gc.sh"
FAILURES=0

check() {
  local desc="$1" expected="$2" actual="$3"
  if [ "$actual" = "$expected" ]; then
    echo "ok: $desc"
  else
    echo "FAIL: $desc"
    echo "  expected: $expected"
    echo "  actual:   $actual"
    FAILURES=$((FAILURES + 1))
  fi
}

check_exists() {
  local desc="$1" path="$2"
  if [ -e "$path" ]; then echo "ok: $desc"; else
    echo "FAIL: $desc (missing: $path)"; FAILURES=$((FAILURES + 1))
  fi
}

check_absent() {
  local desc="$1" path="$2"
  if [ ! -e "$path" ]; then echo "ok: $desc"; else
    echo "FAIL: $desc (still present: $path)"; FAILURES=$((FAILURES + 1))
  fi
}

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

git_init() {
  git init -q -b main "$1"
  git -C "$1" config user.email t@t
  git -C "$1" config user.name t
  git -C "$1" config protocol.file.allow always
}

# --- фикстуры: сабмодуль-источник и чекаут проекта с сабмодулем ---------
git_init "$TMP/sub-src"
echo sub > "$TMP/sub-src/sub.txt"
git -C "$TMP/sub-src" add . && git -C "$TMP/sub-src" commit -qm sub

git_init "$TMP/src"
echo base > "$TMP/src/f.txt"
git -C "$TMP/src" add . && git -C "$TMP/src" commit -qm base
git -C "$TMP/src" -c protocol.file.allow=always submodule add -q "$TMP/sub-src" foilcap-spec
git -C "$TMP/src" commit -qm "add submodule"

ENV_ROOT="$TMP/envs"
mkdir -p "$ENV_ROOT"

sweep() {
  # $1 = чекаут (cwd), $2.. = строки; UWUWU_ENV_ROOT изолирует env-корень.
  local cwd="$1"; shift
  (cd "$cwd" && UWUWU_ENV_ROOT="$ENV_ROOT" bash "$SCRIPT" sweep "$@")
}

make_worktree() {
  # $1 = row, $2 = инициализировать сабмодуль (yes/no)
  local row="$1"
  git -C "$TMP/src" worktree add -q -b "work/task-$row" "$ENV_ROOT/$row/repo" HEAD
  if [ "$2" = "yes" ]; then
    git -C "$ENV_ROOT/$row/repo" -c protocol.file.allow=always submodule update --init -q
  fi
}

# --- сабмодуль инициализирован: SWEPT (баг #2848) ------------------------
make_worktree 42 yes
check "submodule init in worktree 42 (leading space = initialized)" \
  " " "$(git -C "$ENV_ROOT/42/repo" submodule status | cut -c1)"
check "clean porcelain with initialized submodule" \
  "" "$(git -C "$ENV_ROOT/42/repo" status --porcelain)"
check "initialized submodule sweeps" \
  "ENV-GC 42 SWEPT" "$(sweep "$TMP/src" 42 2>"$TMP/err42")"
check "successful submodule sweep is silent on stderr" \
  "" "$(cat "$TMP/err42")"
check_absent "env 42 removed" "$ENV_ROOT/42"

# --- трекнутая грязь: DIRTY без мутаций ----------------------------------
make_worktree 43 yes
echo dirty >> "$ENV_ROOT/43/repo/f.txt"
check "tracked dirty blocks sweep" \
  "ENV-GC 43 DIRTY" "$(sweep "$TMP/src" 43)"
check_exists "dirty env 43 untouched" "$ENV_ROOT/43/repo/f.txt"
check "dirty content preserved" \
  "dirty" "$(tail -n1 "$ENV_ROOT/43/repo/f.txt")"

# --- только untracked-грязь: UNTRACKED с --force --------------------------
make_worktree 48 yes
echo untracked > "$ENV_ROOT/48/repo/new.txt"
check "untracked-only sweeps as UNTRACKED" \
  "ENV-GC 48 UNTRACKED" "$(sweep "$TMP/src" 48)"
check_absent "env 48 removed" "$ENV_ROOT/48"

# --- гейт --force (#2848 ревью): plain-отказ без сабмодулей не форсится ---
# Стаб git: plain worktree remove всегда отказывает без сноса, прочее —
# настоящий git; FAKE_SUB_STATUS подменяет вывод submodule status.
REAL_GIT="$(command -v git)"
export REAL_GIT
mkdir -p "$TMP/stubbin"
cat > "$TMP/stubbin/git" <<'STUB'
#!/usr/bin/env bash
case " $* " in
  *" worktree remove "*)
    case " $* " in *" --force "*) ;; *) exit 1 ;; esac ;;
  *" submodule status "*)
    if [ -n "${FAKE_SUB_STATUS:-}" ]; then
      printf '%s\n' "$FAKE_SUB_STATUS"
      exit 0
    fi ;;
esac
exec "$REAL_GIT" "$@"
STUB
chmod +x "$TMP/stubbin/git"

sweep_stub() {
  # $1 = cwd, $2 = вывод submodule status от стаба (пусто = настоящий), $3.. = строки
  local cwd="$1" extra="$2"
  shift 2
  (cd "$cwd" && PATH="$TMP/stubbin:$PATH" FAKE_SUB_STATUS="$extra" UWUWU_ENV_ROOT="$ENV_ROOT" bash "$SCRIPT" sweep "$@")
}

make_worktree 46 no
check "plain-refusal without submodules is not forced" \
  "ENV-GC 46 FAIL (worktree remove)" "$(sweep_stub "$TMP/src" "" 46)"
check_exists "env 46 untouched after gate refusal" "$ENV_ROOT/46/repo/f.txt"

make_worktree 47 no
check "U-status submodule passes the gate" \
  "ENV-GC 47 SWEPT" "$(sweep_stub "$TMP/src" "U0000000000000000000000000000000000000000 foilcap-spec" 47)"
check_absent "env 47 removed via gated force" "$ENV_ROOT/47"

make_worktree 49 no
git -C "$TMP/src" worktree lock "$ENV_ROOT/49/repo"
check "locked worktree is FAIL" \
  "ENV-GC 49 FAIL (worktree remove)" "$(sweep "$TMP/src" 49)"
locked_err="$(sweep "$TMP/src" 49 2>&1 >/dev/null)"
case "$locked_err" in
  *locked*) echo "ok: plain-refusal reason printed on FAIL" ;;
  *) echo "FAIL: plain-refusal reason printed on FAIL (stderr: $locked_err)"; FAILURES=$((FAILURES + 1)) ;;
esac
check_exists "locked env 49 untouched" "$ENV_ROOT/49/repo/f.txt"

# Locked + инициализированный сабмодуль: гейт пройден, --force отказал —
# буфер plain-отказа не печатается (причина одна, от --force-вызова).
make_worktree 50 yes
git -C "$TMP/src" worktree lock "$ENV_ROOT/50/repo"
check "locked submodule worktree is FAIL" \
  "ENV-GC 50 FAIL (worktree remove)" "$(sweep "$TMP/src" 50 2>"$TMP/err50")"
check "locked submodule: single fatal line in stderr" \
  "1" "$(grep -c '^fatal:' "$TMP/err50")"
check_exists "locked submodule env 50 untouched" "$ENV_ROOT/50/repo/f.txt"

# --- гарды ABSENT / NOREPO / FOREIGN -------------------------------------
check "absent env" "ENV-GC 99 ABSENT" "$(sweep "$TMP/src" 99)"

mkdir -p "$ENV_ROOT/44/repo"
check "no repo/.git is NOREPO" "ENV-GC 44 NOREPO" "$(sweep "$TMP/src" 44)"
check_exists "norepo env untouched" "$ENV_ROOT/44/repo"

# Каркас без repo (#3156): repo/ нет вовсе, только logs/scratch — сносится.
mkdir -p "$ENV_ROOT/51/logs" "$ENV_ROOT/51/scratch"
check "shell without repo is SWEPT" "ENV-GC 51 SWEPT" "$(sweep "$TMP/src" 51)"
check_absent "shell env 51 removed" "$ENV_ROOT/51"

git_init "$TMP/foreign-src"
echo f > "$TMP/foreign-src/f.txt"
git -C "$TMP/foreign-src" add . && git -C "$TMP/foreign-src" commit -qm f
mkdir -p "$ENV_ROOT/45"
git clone -q "$TMP/foreign-src" "$ENV_ROOT/45/repo"
check "foreign worktree" "ENV-GC 45 FOREIGN" "$(sweep "$TMP/src" 45)"
check_exists "foreign env untouched" "$ENV_ROOT/45/repo/f.txt"

if [ "$FAILURES" -gt 0 ]; then
  echo "task-env-gc.test.sh: $FAILURES failures"
  exit 1
fi
echo "task-env-gc.test.sh: all green"

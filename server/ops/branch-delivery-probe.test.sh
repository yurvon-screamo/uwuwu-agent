#!/bin/bash
# Shell-тест пробы доставки ветки (#2610): классификация ahead на
# временной git-репозитории — формы remote/local, максимум, резолв main
# тремя путями, fetch-fail, no-branch-ref.
set -u

SCRIPT="$(cd "$(dirname "$0")" && pwd)/branch-delivery-probe.sh"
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

probe() {
  (cd "$1" && bash "$SCRIPT" "$2")
}

setup_repo() {
  # $1 = dir, $2 = main branch name; leaves $dir/work as clone with origin.
  local dir="$1" main="$2"
  mkdir -p "$dir"
  git init --bare -q -b "$main" "$dir/origin.git"
  git clone -q "$dir/origin.git" "$dir/seed" 2>/dev/null
  (
    cd "$dir/seed" || exit 1
    git config user.email t@t && git config user.name t
    echo base > f.txt && git add f.txt && git commit -qm base
    git push -q origin "$main"
  )
  git clone -q "$dir/origin.git" "$dir/work" 2>/dev/null
  (
    cd "$dir/work" || exit 1
    git config user.email t@t && git config user.name t
  )
}

commit_to() {
  # $1 = dir, $2 = file content marker
  (cd "$1" && echo "$2" >> f.txt && git add f.txt && git commit -qm "$2")
}

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# --- master-доска: формы и максимум -------------------------------------
setup_repo "$TMP/m" master
(
  cd "$TMP/m/work" || exit 1
  git checkout -q -b work/task-1
  commit_to . c1
  git push -q origin work/task-1
)
check "remote ahead=1 form=remote (HEAD resolv)" \
  "BRANCH-PROBE main=master form=remote ahead=1" \
  "$(probe "$TMP/m/work" work/task-1)"

commit_to "$TMP/m/work" c2
check "local ahead=2 wins over remote ahead=1 (max)" \
  "BRANCH-PROBE main=master form=local ahead=2" \
  "$(probe "$TMP/m/work" work/task-1)"

(
  cd "$TMP/m/work" || exit 1
  git checkout -q -b work/done-1 origin/master
  git push -q origin work/done-1
)
check "branch at main ahead=0 (delivered)" \
  "BRANCH-PROBE main=master form=remote ahead=0" \
  "$(probe "$TMP/m/work" work/done-1)"

check "unknown branch ref" \
  "BRANCH-PROBE error=no-branch-ref" \
  "$(probe "$TMP/m/work" work/absent-9)"

# main fallback: origin/HEAD снесён — резолв по origin/master.
git -C "$TMP/m/work" symbolic-ref -d refs/remotes/origin/HEAD
check "no origin/HEAD — fallback origin/master" \
  "BRANCH-PROBE main=master form=local ahead=2" \
  "$(probe "$TMP/m/work" work/task-1)"

# fetch fail: origin указывает в никуда.
git -C "$TMP/m/work" remote set-url origin "$TMP/m/gone.git"
check "fetch failure" \
  "BRANCH-PROBE error=fetch" \
  "$(probe "$TMP/m/work" work/task-1)"
git -C "$TMP/m/work" remote set-url origin "$TMP/m/origin.git"

# local-only branch (не запушена): remote-tracking отсутствует.
(
  cd "$TMP/m/work" || exit 1
  git checkout -q -b work/local-only
  commit_to . c9
)
check "local-only branch ahead=1 form=local" \
  "BRANCH-PROBE main=master form=local ahead=1" \
  "$(probe "$TMP/m/work" work/local-only)"

# --- main-доска: третий путь резолва --------------------------------------
setup_repo "$TMP/n" main
(
  cd "$TMP/n/work" || exit 1
  git checkout -q -b feat
  commit_to . c1
  git push -q origin feat
)
git -C "$TMP/n/work" symbolic-ref -d refs/remotes/origin/HEAD
check "no origin/HEAD, no master — fallback origin/main" \
  "BRANCH-PROBE main=main form=remote ahead=1" \
  "$(probe "$TMP/n/work" feat)"

if [ "$FAILURES" -gt 0 ]; then
  echo "branch-delivery-probe.test.sh: $FAILURES failures"
  exit 1
fi
echo "branch-delivery-probe.test.sh: all green"

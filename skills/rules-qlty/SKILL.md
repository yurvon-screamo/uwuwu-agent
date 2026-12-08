---
name: rules-qlty
description: Use the qlty tool for linting and code-quality checks inside a git repo with qlty initialized. Covers delta-vs-baseline reporting. Use when the user mentions qlty.
---

# Qlty Tool Documentation

Always run `qlty` in addition to manual review, inside a Git repository with qlty initialized.

## The N=0 trap

`qlty check --no-fix --no-progress --upstream <main>` does not print a file count outside a TTY. Add `--verbose`. Read the `Checked N modified file(s)` line, for example `Checked 7 modified files`. Without `--verbose`, the output has no N. This also holds for `--filter=<plugin>` runs.

- If N=0 (no `Checked` line under `--verbose` and an empty `git diff --name-only <main>...HEAD`) → do NOT trust «No issues»; use the native toolchain as the primary linter.
- If N>0 → qlty is valid, trust it.

The diagnostic «No modified files for checks were found on your branch» has one-way meaning in a tracked checkout. Its absence proves a real `--upstream` run. Its presence proves nothing: the same diagnostic appears next to a real run. Only `--upstream` controls scope. To confirm an empty delta, run `git diff --name-only <main>...HEAD`. Use `delta n/a` only when that diff is empty.

## Delta vs baseline (the check line of the report)

The Lint row of the engineer report is one of these forms — a bare «qlty clean» is forbidden (it masks baseline debt):

- `qlty: delta clean (upstream <main>)` — qlty reports «No issues» on the delta.
- `qlty: delta n/a — no changed paths against upstream, baseline N` — docs-only / pure-deletion PR / synchronized branch.
- `qlty: delta P findings, baseline N` — P = findings on PR lines; all fixed before the PR.

Invocations:

- **delta**: `qlty check --no-fix --no-progress --upstream <main>` — qlty detects changed paths against upstream itself and reports only findings in added/changed lines; a moved line counts as new («touched it — clean it»).
- **scope**: `--upstream` and PATHS are mutually exclusive in both `check` and `smells`. Use upstream for a delta, or PATHS for explicit files. Never combine them: `error: the argument '--upstream' cannot be used with specified [PATHS]`.
- **smells**: `qlty smells --quiet --upstream <main>` — `smells` has no `--no-progress`. That flag gives `error: unexpected argument '--no-progress' found`. Use `--quiet` for clean output.
- **baseline**: `qlty check --all` — the «N issues» counter, a snapshot at report time; the reviewer verifies by delta, not by N.

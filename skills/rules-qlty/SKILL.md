---
name: rules-qlty
description: Use the qlty tool for linting and code-quality checks inside a git repo with qlty initialized. Covers delta-vs-baseline reporting. Use when the user mentions qlty.
---

# Qlty Tool Documentation

Always run `qlty` in addition to manual review, inside a Git repository with qlty initialized.

## The N=0 trap

`qlty check --no-fix --no-progress --upstream <main>` does not print a file count. Add `--verbose`. Read the `Checked N modified file(s)` line, for example `Checked 7 modified files`. Without `--verbose`, the output has no N. This also holds for `--filter=<plugin>` runs.

N is the sum over all plugins, including cached plugins absent from the table, not the number of files in the delta. One file counts once per matching plugin. Read the file count from `git diff --name-status`; do not compare it with N.

- If N=0 — no `Checked` line under `--verbose` → do NOT trust «No issues»; use the native toolchain as the primary linter. Report `delta n/a`.
- If N>0 → qlty is valid, trust it. Report `delta clean` only after you read N.

N=0 means that qlty has no checkable targets. An empty diff, a pure-deletion delta, and a delta made only of excluded paths all give N=0. Check the count, not the diff.

The diagnostic «No modified files for checks were found on your branch» is inconclusive. In qlty 0.668.0 it appears when the target set is empty. Its absence proves a real `--upstream` run. Its presence alone proves nothing. Only `--upstream` controls scope.

## The dead clippy plugin

A clippy invocation that dies with exit 101 in hundredths of a second on a Rust file is a broken plugin, not a clean lint — qlty still prints «Success» and «No issues», so the slice is silently empty. The root cause in this repo was qlty's bundled toolchain (rust 1.77.2 from the qlty cache) not parsing `Cargo.lock` v4 / `edition2024`; the plugin was removed from `.qlty/qlty.toml` (#2314). The primary lint for Rust is the native `cargo clippy` (CI rust job plus the local gate); qlty never covers clippy here.

## Delta vs baseline (the check line of the report)

The Lint row of the engineer report is one of these forms — a bare «qlty clean» is forbidden (it masks baseline debt):

- `qlty: delta clean (upstream <main>, N targets checked)` — qlty reports «No issues» and `--verbose` prints `Checked N modified file(s)` with N>0.
- `qlty: delta n/a — no checkable targets (Checked line absent), baseline N` — empty diff, pure-deletion PR, excluded-only delta, synchronized branch.
- `qlty: delta P findings, baseline N` — P = findings on PR lines; all fixed before the PR.
- `qlty: n/a — repo not initialised; lint: <command> — <result>` — the repository has no `.qlty/` (qlty not initialised): `qlty_review` is not called, the machine layer is the repository's native toolchain.

Invocations:

- **delta**: `qlty check --no-fix --no-progress --verbose --upstream <main>` — qlty detects changed paths against upstream itself and reports only findings in added/changed lines; a moved line counts as new («touched it — clean it»). Read `Checked N modified file(s)` before you choose the report form.
- **scope**: `--upstream` and PATHS are mutually exclusive in both `check` and `smells`. Use upstream for a delta, or PATHS for explicit files. Never combine them: `error: the argument '--upstream' cannot be used with specified [PATHS]`.
- **smells**: `qlty smells --quiet --upstream <main>` — `smells` has no `--no-progress`. That flag gives `error: unexpected argument '--no-progress' found`. Use `--quiet` for clean output.
- **baseline**: `qlty check --all` — the «N issues» counter, a snapshot at report time; the reviewer verifies by delta, not by N.

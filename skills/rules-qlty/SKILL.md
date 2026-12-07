---
name: rules-qlty
description: Use the qlty tool for linting and code-quality checks inside a git repo with qlty initialized. Covers delta-vs-baseline reporting. Use when the user mentions qlty.
---

# Qlty Tool Documentation

Always run `qlty` in addition to manual review, inside a Git repository with qlty initialized.

## The N=0 trap

Checking the structure of N files in the output:

- If N=0 → do NOT trust «No issues»; use the native toolchain as the primary linter.
- If N>0 → qlty is valid, trust it.

## Delta vs baseline (the check line of the report)

The Lint row of the engineer report is one of these forms — a bare «qlty clean» is forbidden (it masks baseline debt):

- `qlty: delta clean (upstream <main>)` — qlty reports «No issues» on the delta.
- `qlty: delta n/a — no changed paths against upstream, baseline N` — docs-only / pure-deletion PR / synchronized branch.
- `qlty: delta P findings, baseline N` — P = findings on PR lines; all fixed before the PR.

Invocations:

- **delta**: `qlty check --no-fix --no-progress --upstream <main>` — qlty detects changed paths against upstream itself and reports only findings in added/changed lines; a moved line counts as new («touched it — clean it»).
- **baseline**: `qlty check --all` — the «N issues» counter, a snapshot at report time; the reviewer verifies by delta, not by N.

## Reading gotcha

The diagnostic «No modified files for checks were found on your branch» in tracked checkouts is printed next to a real `--upstream` run and does not mean «nothing to check» — only `--upstream` controls scope.

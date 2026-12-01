---
name: rules-qlty
description: Run linters, compute code quality metrics, and find code smells using the qlty tool. Use when analyzing code quality, running linters, checking code smells, or when the user mentions qlty.
---

# Qlty Tool Documentation

Always use the `qlty` tool in addition to manual review. It should be run inside a Git repository with Qlty initialized.

## Commands

### `qlty check [OPTIONS] [PATHS]...`

Run linters. By default, only changed files are analyzed.

- `qlty check` — Run on changed files in the current branch
- `qlty check --all` — Run on all files
- `qlty check --all --filter=eslint` — Run only ESLint on all files
- `qlty check web/` — Run on a specific folder

### `qlty metrics [OPTIONS] [PATHS]...`

Compute code quality metrics.

- `qlty metrics --all --max-depth 2` — Metrics summary by directories
- `qlty metrics --all --sort complexity --limit 10` — Overview of the 10 most complex files
- `qlty metrics --functions <file>` — View function-level metrics for a file

### `qlty smells [OPTIONS] [PATHS]...`

Find code smells such as duplication and complexity.

- `qlty smells` — Analyze the current branch
- `qlty smells --all` — Analyze the entire project
- `qlty smells --all --no-duplication` — Skip duplication analysis
- `qlty smells --upstream origin/main` — Analyze relative to a specific branch

## Usage Instructions

1. **Environment check**: Make sure you are in a Git repository with `qlty` initialized.
2. **Command selection**: Choose between `check` (linting), `metrics` (quality scores), or `smells` (complexity/duplication).
3. **Execution**: Run the command using the `Shell` tool.
4. **Output analysis**: Review the tool results and fix any detected issues.

Checking structure of N files in the output.
- If N=0 → do NOT trust «No issues»; in that case use the native toolchain as the primary linter
- If N>0 → qlty is valid, trust it.

## Delta vs baseline (the check line of the report)

The Lint row of the engineer report is one of these forms — a bare «qlty clean»
is forbidden (it masks the repo's baseline debt):

- `qlty: delta clean (upstream <main>)` — qlty reports «No issues» on the delta;
- `qlty: delta n/a — no changed paths against upstream, baseline N` — docs-only /
  pure-deletion PR / synchronized branch;
- `qlty: delta P findings, baseline N` — P = findings on the PR lines (upstream mode
  shows only new ones); all are fixed before the PR.

Invocations:

- **delta**: `qlty check --no-fix --no-progress --upstream <main>` — a native line-level
  delta: qlty detects the changed paths against upstream itself and reports findings only
  in added/changed lines of the PR (pre-existing debt of a touched file is not shown).
  A moved line counts as new: a line caught in the diff (even a moved old one) is checked
  as new — «touched it — clean it».
- **baseline**: `qlty check --all`, the counter — the «N issues» line; N is a snapshot at
  report time. The reviewer verifies by the delta run, not by N.

Reading gotcha: the diagnostic «No modified files for checks were found on your branch»
in tracked checkouts is printed next to a real --upstream run and does not mean «nothing
to check» — only --upstream controls the scope.

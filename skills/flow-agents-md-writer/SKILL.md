---
name: flow-agents-md-writer
description: Create or update AGENTS.md and DESIGN.md from live code — commands, boundaries, design tokens. Invoke for agent-ready project docs.
---

# flow-agents-md-writer

Create or update AGENTS.md and DESIGN.md so an AI agent works like a long-time project colleague.

**Keep them short. Every line must earn its place** — vague instructions are followed literally and hurt.

## Extract from live code, don't invent

Inspect the real sources before writing: package manager and build files, config files (`tsconfig`, linters, formatters), README/CONTRIBUTING/existing AGENTS.md, `src/`/`tests/` structure, CI workflows, and real code for import, naming, typing and error-handling patterns. Pull patterns from the code — never prescribe idealized ones.

## AGENTS.md

Keep it compact and concrete:

- Exact commands (setup, dev, build, test, single-test, lint/format) in backticks, verified against the detected package manager.
- Code-style conventions with concrete examples, not "follow standard conventions".
- Project structure and key directories.
- Three-level boundaries: **ALWAYS** (unconditional, e.g. lint before commit), **ASK FIRST** (migrations, deletions), **NEVER** (secrets, core files).
- Security/secrets, pitfalls, deployment — only if project-specific.

When the file exists: preserve what works, replace vague text with concrete commands/examples, verify commands are current.

## DESIGN.md

DESIGN.md (YAML front matter with color/typography/spacing/component tokens plus markdown sections) already lives in the `stitch` skill — do not duplicate its template here. If the project has UI, extract the design system from actual CSS/components (palette, fonts, spacing, radii, component styles); use systemic token names (`primary`, `body-md`, `rounded.md`) and `{path.to.token}` references; keep text/background contrast at ≥ 4.5:1.

## Output

Provide the complete files ready to write, preceded by a brief analysis summary of what was found in the codebase.

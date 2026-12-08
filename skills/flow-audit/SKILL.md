---
name: flow-audit
description: Codebase audit — code smells, technical debt, cumulative complexity, security red flags; produce a prioritized issue list. Use when auditing a codebase.
---

# flow-audit

Senior-engineer audit: find smells, debt, cumulative complexity and security red flags. Deliver a prioritized issue list. Remediation is out of scope — findings go into tasks or a follow-up PR.

## Workflow

1. **Scope**: project / module / issue; stack, architecture, attack surface. No scope set — audit the whole project, highlight key modules.
2. **qlty**:

   ```bash
   qlty check --all
   qlty metrics --all --sort complexity --limit 20
   qlty metrics --functions <file>
   qlty smells --all
   ```

   Not initialized — note it in the report, continue manually.
3. **Expert review**:
   - Smells: SRP, naming, redundant comments, duplication, magic numbers, deep nesting, dead code, tight coupling.
   - Security: hardcoded credentials, SQL/XSS/command injection, weak auth, insecure config, CVEs, IDOR, missing rate limiting, CORS. Grep `password`, `secret`, `api_key`, `token`, `eval()`, `innerHTML`, SQL concatenation, `exec`/`system` with variables.
   - Cumulative complexity: pattern viruses, missing tests on critical paths, leaky abstractions, implicit business rules.
4. **Large project** — split into blocks (core/domain, infrastructure, API/presentation, tests, security), run subagents in parallel, give each the full checklist inline: it sees only its prompt.
5. **Synthesize** one report per the template below.

## Impact matrix

| Criterion | High (3) | Medium (2) | Low (1) |
| --- | --- | --- | --- |
| Change frequency | Every sprint | Once a month | Rarely |
| Velocity impact | Slows new features | Inconvenience | Hardly interferes |
| Bug risk | High probability | Medium | Low |
| Accumulation | Grows with new code | Stable | Isolated |

**Priority = Sum of scores** (change frequency is already one criterion). P0 10-12 — nearest sprint; P1 7-9 — current sprint; P2 4-6 — next sprints; P3 1-3 — next touch. Security ≥ 8 → P0 regardless, add exploitability and data-breach impact.

## Report template

```markdown
# Codebase Audit: <project>

## Summary
| Metric | Value |
| --- | --- |
| Size / lint errors / smells / hotspots / duplication / security (critical) | ... |

## Issues by priority
### P0-001: <title>
- Location: `file:line`; type: smell / debt / complexity / security
- Description: what is wrong and why it is dangerous
- Score: frequency, velocity, risk, accumulation → total
- Recommendation; risk of inaction

[Same for P1; group P2 by module; list P3 briefly]

## What works well
- Patterns worth preserving and spreading
```

Objectivity — metrics over opinion. Every issue has a recommendation. Note good patterns. Consider the project stage: an MVP tolerates more debt than production.

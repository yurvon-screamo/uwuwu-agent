---
name: engineer-typescript
description: TypeScript specifics — strict typing, async, tooling, errors.
---

# TypeScript

> General rules in `rules-clean-code`; only TS specifics here.

- `"strict": true`; no `any` — use `unknown`/type guards.
- Prefer `async/await`; no nested `.then()`.
- Validation: Zod. Runtime: Node LTS, pnpm, Bun, Deno. Lint/format: ESLint + Prettier.
- Custom error classes; discriminated unions for typed errors.

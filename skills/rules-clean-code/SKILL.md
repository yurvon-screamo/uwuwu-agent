---
name: rules-clean-code
description: Apply these rules to ensure code cleanliness, readability, and maintainability. Use when working with code.
---

# Clean Code

Optimize for the reader. Code is read far more often than it is written.

- One responsibility per function and per module; name it in one sentence without "and".
- Names disclose intent. Prefer domain-specific names over generic ones; follow project conventions.
- No redundant comments. Comment only a non-obvious why: a trade-off, an external contract, a magic value.
- Delete commented-out code; git keeps the history.
- Prefer idiomatic syntax over shorter syntax; never compress logic at the expense of clarity.
- DRY applies to knowledge, not to identical text. Extract on the third occurrence, when copies change together.
- Add no abstraction without a real domain name.
- Subtract before you add: remove what became redundant first.
- Attack the premise: two fixes failing the same check share a wrong premise. Write it in one sentence, find what holds the imbalance, fix it, and do not start a third fix.

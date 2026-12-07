---
name: engineer-csharp
description: C#/.NET specifics — typing, async, DI, stack.
---

# C#/.NET

> General rules in `rules-clean-code`; only C# specifics here.

- Nullable Reference Types enabled; no possible `NullReferenceException`.
- NEVER `.Result`/`.Wait()` — propagate async with CancellationToken.
- DI via constructors.
- JSON: `System.Text.Json`, not Newtonsoft.
- Small services: Minimal APIs over controllers.

---
name: engineer-python
description: Python specifics — typing, tooling, errors. Apply when working with Python code.
---

# Python

> General rules in `rules-clean-code`; only Python specifics here.

- `T | None` over `Optional[T]`; never `Any` — use `object`/`Protocol`/generics.
- ALWAYS `pathlib.Path`, never `os.path`.
- NEVER bare `except:` — specify the exception type.
- `uv`, `ruff`, `mypy --strict`, `pytest`.

Workflow: `ruff check .`, `ruff format .`, `mypy --strict .`, `pytest`.

---
name: engineer-rust
description: Rust specifics — safety, crates, workflow. Apply when working with Rust code.
---

# Rust

> General rules in `rules-clean-code`; only Rust specifics here.

- **`unsafe` only with justification** — same contract as `opencodereview/rule.json`
- **NEVER use the `regex` crate** — use manual parsing or other approaches

Crates: tokio, serde, tracing, clap; thiserror for libraries, anyhow for applications.

Workflow: `cargo clippy`, `cargo fmt`, `cargo test`.

---
name: rules-logging
description: Stack-neutral logging rules — structured records with a fixed schema (timestamp, severity, event, trace context, resource, attributes), stable event names and message grammar. Use when adding or standardizing logging in a service.
---

# Logging
Rule: logs are structured named fields (never interpolated strings), with a stable `event` per event class and a mandatory correlation id on every record.

| Field | Meaning |
| --- | --- |
| `timestamp` | When the event occurred (`observed_timestamp` when the collector saw it). |
| `severity` | Level by meaning; never log normal flow at ERROR. |
| `event` | Stable enum-like event class; keep variable data in `attributes`. |
| `trace context` | W3C `trace_id` / `span_id` / `trace_flags`; bind the correlation id at request entry. |
| `resource` | Emitter identity — `service.name`, `host.name`; bind once at process start. |
| `attributes` | Event-specific key-value data — params, durations, paths. |
Message grammar (in order of preference):

| Mode | Form | Example |
| --- | --- | --- |
| ACTION | Verb (past simple) → object → details | `Created task` |
| PROGRESS | Verb (present participle) → object → details | `Loading audio file` (sparingly) |
| STATUS | State / fact | high-level error conditions only |
Errors: an error event uses ACTION and starts with `failed to`; state the cause with `due to` when known; keep the machine-readable cause in a field (`error.type`, `error.message`).
Never log credentials, tokens or personal data.

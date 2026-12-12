# uwuwu-agent

A personal development setup built on opencode and GitHub. AI agents handle tasks from initial spec to merged PR, while the owner files issues, answers questions, and signs off on finished work.

The repository contains two parts: `uwuwu-server`, a Rust server that drives the workflow, and the opencode configuration (agent prompts, skills, plugins, and commands).

## Why

A coding agent handles a single diff well, but real tasks require clarifying requirements, planning, reviews, testing, and acceptance. Doing all of that manually across separate chats loses context between sessions and turns coordinating agents into a chore.

`uwuwu` ties these steps together around its own server: tasks move across a Kanban board, notes from completed sessions go into a wiki, and recurring work runs on a schedule.

## How it works

Task state lives in the server's PostgreSQL database: tasks, board statuses, wiki documents, and goals. GitHub remains the code and PR host.

`uwuwu-server` watches the boards and incoming comments. When a task changes stage, the server starts the corresponding opencode agent:

- analyst for a new issue
- developer for a task in progress
- reviewers for a finished plan, code, or tests
- tester once review passes

Each new session starts with the owner's context and project docs already loaded. Review feedback sends the task back for rework. After review and tests pass, the PR merges automatically, leaving final acceptance to the owner.

```mermaid
flowchart LR
  O["Owner"] -->|"issues, questions, acceptance"| H["PostgreSQL (uwuwu-server)<br>tasks, boards, wiki, goals"]
  S["uwuwu-server"] <-->|"statuses, comments, PRs, docs"| H
  S -->|"session runs"| A["Agents (opencode)<br>one or more machines"]
  A -->|"MCP: tasks, wiki, search, files"| S
  A -->|"PRs, edits (code repos)"| H

```

## Server (`uwuwu-server`)

Written in Rust and split into three crates: `domain`, `usecase`, and `server`.

* **Task pipeline.** Watches Kanban boards, starts and wakes agents as stages change, auto-merges verified PRs, and caps concurrent sessions based on priorities and peak-hour schedules.
* **MCP API.** Exposes `uwuwu_*` tools behind bearer-token auth so agents can manage issues, boards, wiki pages, search, and files through one interface.
* **Wiki.** Lives in PostgreSQL alongside tasks; agents read and update it via MCP.
* **Search.** Supports full-text search, heading search, and semantic search with embeddings. Embeddings run on a local model over a tunnel with no external API calls, and a failing search backend returns an explicit error.
* **Scheduled jobs.** Schedules and prompts live in markdown files. The server triggers cron runs and logs executions and stalls.
* **Dreamer (`dreamer`).** Reviews finished work and writes useful findings back to the wiki: a task once it reaches Done (one run per task, the task's whole session package), and root sessions outside tasks after they stop (cron runs, the owner's chats — not their child agents): doc updates, architecture decisions, and lessons learned.
* **Operations.** Connects remote worker machines over a relay tunnel with per-project routing and logs pipeline failures.

## Repository layout

* `server/` — `uwuwu-server` source code
* `agents/` — agent prompts (analyst, developer, reviewers, tester, dreamer) and the task template
* `skills/` — opencode skills (languages, quality rules, document formats, external tools)
* `plugins/` — opencode plugins
* `commands/` — opencode slash commands
* `lib/` — shared TypeScript code for plugins and tests
* `scripts/` — standalone machine-side helpers (offline test suite for skills frontmatter: `skills-frontmatter.test.sh`)
* `opencodereview/` — automated code review rules
* `AGENTS.md` — general instructions for agents
* `opencode.json`, `cli.json` — opencode configuration
* `link.sh` — symlinks local machine configs to this repository
* `Dockerfile` — `rathole` relay image for tunnels to worker machines and the local embedding model

## Stack

Rust (axum, tokio), TypeScript, opencode, GitHub API, Railway.

## License

MIT

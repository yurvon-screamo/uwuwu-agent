---
name: stitch
description: >-
  Use when the user invokes /stitch, onboards a repo to Stitch Loop, turns an
  existing app into Stitch designs, captures or uploads screens, generates or
  edits screens, extracts or reviews DESIGN.md, manages design systems, or works
  with Loop workspaces, priorities, insights, solutions, workspace skills,
  connections, or the wiki. Also use to find the biggest-impact or quickest
  solution, prove a finding, or answer product questions.
---

# Stitch

This skill is the single entry point for Stitch Canvas design work and Stitch Loop workspaces. Route the user's request to the matching workflow or reference below. **The remote Stitch MCP v2 (`/mcp/v2`) is the only MCP transport** for Canvas work (`tools.stitch.*` in Code Mode); the `stitch` CLI binary stays for operations no MCP exposes (see Transport below). All projects are DESIGN_V2 (canvas/VFS-backed). Check `stitch status --flow=loop --json` (or `--flow=design`) first when workspace, repository, dev server, or project state matters.

## Route by intent

- Onboard a repository or set up Stitch Loop from scratch: [flows/prototype.md](flows/prototype.md)
- Bring an existing app into a Canvas project with no workspace: [references/code-to-design.md](references/code-to-design.md)
- Discover routes or capture HTML snapshots from a dev server, browser, or built file: [references/capture-screens.md](references/capture-screens.md)
- Upload captured HTML, images, or `DESIGN.md` to a Stitch project: [references/upload.md](references/upload.md)
- Extract a `DESIGN.md` specification from existing frontend code: [references/design-md.md](references/design-md.md)
- Author, validate, or sync `DESIGN.md` with the design flow state machine: [flows/design.md](flows/design.md)
- List, inspect, create, update, or apply Stitch design systems: [references/design-system.md](references/design-system.md)
- Generate new screens, explore variants, or edit existing screens on Stitch Canvas: [references/generate-screens.md](references/generate-screens.md)
- Enhance a rough UI prompt with design vocabulary and style terms: [references/prompt-keywords.md](references/prompt-keywords.md)
- Map product types, component patterns, and layout principles before generating screens: [references/design-mappings.md](references/design-mappings.md)
- Review a running local app against `DESIGN.md` using a captured snapshot: [flows/review.md](flows/review.md)
- Recover from a Loop onboarding state: [references/loop-states.md](references/loop-states.md)
- Pick, pin, or resolve a workspace: [references/workspaces.md](references/workspaces.md)
- Set up a workspace, write priorities, and act on insights (Orient, Focus, Understand, Act, Refine): [references/workflow.md](references/workflow.md)
- Set priorities, autonomy levels, or triage insights: [references/priorities-and-insights.md](references/priorities-and-insights.md)
- Find the one root-cause solution that makes other work unnecessary: [references/biggest-impact.md](references/biggest-impact.md)
- Find the quickest, lowest-risk solution to ship first: [references/low-hanging-fruit.md](references/low-hanging-fruit.md)
- Prove or disprove a finding, bug, or insight with evidence: [references/prove-finding.md](references/prove-finding.md)
- Answer product questions from insights, solutions, and context: [references/chat.md](references/chat.md)
- Explore or report on a workspace as a directory tree: [references/narrative.md](references/narrative.md)
- Inspect, patch, create, or reset workspace skills: [references/workspace-skills.md](references/workspace-skills.md)
- Calibrate workspace skills for UI prototyping: [references/skill-calibration.md](references/skill-calibration.md)
- Connect GitHub, Slack, or other tools to a workspace: [references/connections.md](references/connections.md)
- Run a specific command or explore the transports: MCP `tools/list` on the `stitch` server, or `stitch --help`, `stitch <command> --help`, `stitch <command> <resource> --schema`

## Operational rules

- **Check flow state first**: `stitch status --flow=loop --json` (pass `--workspace <id>` to pin a workspace) and `stitch status --flow=design --json` evaluate the onboarding and design state machines (`data.flow`, `data.step`, `data.totalSteps`, `data.state`, `data.nextAction`, `data.facets.capture.devServerUrl`, `data.facets.design`). Bare `stitch status --json` checks sign-in and `canvas.present` only and returns no flow state.
- **Remote MCP v2 only**: Call the Stitch MCP v2 server (`https://stitch.googleapis.com/mcp/v2`) for all Canvas operations. It is registered in the project `opencode.json` as `stitch` (`type: "remote"`, `oauth: false`, header `X-Goog-Api-Key: {env:STITCH_API_KEY}`); the API key is created by the user in Stitch Settings → API Keys and reaches the server through the environment — never write the key value into repo config. The generic OAuth flow is not used: Google's authorization server does not offer dynamic registration to arbitrary MCP clients, while the API-key header is the documented path for editor clients. The v1 endpoint/tools (`list_screens`, `get_screen`, `download_file`, `generate_screen_from_text`) are retired for this workspace — every project is DESIGN_V2. Verified against the live server on 2026-12-13 — v2 exposes 30 tools (re-check with `tools/list` when in doubt):

  | MCP tool group | Tools | Notes |
  |---|---|---|
  | Projects | `project_create`, `project_list`, `project_get`, `project_update`, `project_delete` | `project_create` takes `title` only |
  | Canvas | `canvas_list`, `canvas_show`, `canvas_add`, `canvas_set`, `canvas_remove`, `canvas_resize`, `canvas_batch_update`, `canvas_undelete`, `canvas_render` | `canvas_list(projectId)` returns nodes with `sourceUri`; `canvas_render` only bundles HTML for iframes — it is **not** a screenshot renderer |
  | Files | `file_list`, `file_get`, `file_save` | `file_get(projectId, paths)` returns `content` for text (HTML/CSS/Markdown) or base64 `data` for binary files actually present in the project |
  | Conversations (the design agent) | `conversation_send_message`, `conversation_list`, `conversation_list_messages` | **All generation goes here**: `conversation_send_message(projectId, text, canvasNodeIds?, waitForCompletion?)` — new screens, edits, variants, design-system changes |
  | Comments | `comment_list`, `comment_create`, `comment_get_thread`, `comment_list_threads`, `comment_create_thread`, `comment_resolve_thread`, `comment_reposition_thread`, `comment_update`, `comment_delete`, `comment_delete_thread` | Canvas annotations |

  The local stdio server (`stitch mcp start`, 8 generic tools `stitch_find/get/create/edit/delete/generate/dismiss/url`) mirrors the CLI resource model and is the only MCP surface for Loop-scoped resources (workspaces, contexts, priorities, insights, solutions, skills, webhooks, connections). **Warning**: as of CLI 0.14.x the local MCP server rewrites `skills/stitch/**` in the current repository on startup (observed 2026-12-13: 24 files churned, one deleted, one added). Run it outside a repo or expect the churn — do not use it casually inside this repository; the CLI binary itself does not do this.
- **Seeing a screen (content rule)**: DESIGN_V2 screens have **no screenshot file** — the canvas renders their HTML live, and `file_list` proves no image artifact exists for screens (verified 2026-12-13: browser-created DESIGN_V2 project and `uwuwu.agent` both list zero screen images, only HTML VFS files; the v1 `screenshot:{}` emptiness is the same fact from the other API). To see a screen: `canvas_list` → take the node's `sourceUri` → `file_get` → save the HTML → render it headless (`chromium --headless --screenshot=… --window-size=1280,1024 <file>`) → read the PNG as an image and the HTML as text. Cache the PNG (e.g. `.stitch/screens/<node>.png`) so later agents reuse it without launching a browser again. The agent then has both forms: exact code/tokens and a visual. (V1/TEXT_TO_UI projects, not used here, do store a screenshot file downloadable via v1 `download_file`.)
- **CLI-only operations**: `stitch login`/`logout`, flow evaluation (`stitch status --flow=…`), `stitch capture …`, `stitch upload …` (screen/code/design), `stitch serve`, `stitch github …`, `stitch config set …` (project/workspace binding), `stitch loop link …`, `stitch connect …`, `stitch agent-skills …`, `stitch url …`, workspace-scoped `find/get/create` (workspaces, priorities, insights, solutions, contexts). The flows and references below keep CLI spellings for these operations — that is intentional.
- **Capture rather than generate when importing code**: When turning an existing app into Stitch designs or onboarding a repo, capture real views with `stitch capture` and upload them with `stitch upload screen`. Never call `conversation_send_message` to generate screens during code import or onboarding.
- **Keep the repository clean during capture**: Never edit files in `src/` to bypass login screens or write capture scripts into the repo. `stitch capture browser --url="http://localhost:PORT/ROUTE" -o .stitch/captured-dom.html --json` also writes `.stitch/verify-capture.png` and never uploads automatically. If an auth gate or modal blocks the view, drive the live tab with `chrome-devtools` (`take_snapshot`, `click`, `fill`, `navigate`) and re-run `stitch capture browser --page 1 -o .stitch/captured-dom.html --json` to capture without reloading.
- **Pause before binding or batch uploads**: Confirm with the user before binding a project (`stitch config set project <project-id>`), binding a workspace (`stitch config set workspace <workspace-id>`), or uploading a batch of screens.
- **Guard workspace queries against context bloat**: Raw workspace descriptions can exceed 2.5 MB. Run `stitch find workspaces --limit 10` for summaries, or pass `stitch find workspaces --fields id,displayName,repositories --limit 10 --json` when JSON is needed.
- **Seed priorities from templates**: `stitch create priority --template <id>` (for example `--template ui-prototyping`) creates a standing order from the template registry and syncs its workspace skills (`design-synthesis`, `insight-guidelines`, `assessment-guidelines`).
- **Resolve URLs via the tool**: Print links with `stitch url project <project-id>` or `stitch url screen <screen-id> --project <project-id>` rather than constructing Canvas URLs by hand.
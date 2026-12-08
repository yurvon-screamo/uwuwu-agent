// plugins/qlty-review.ts — тул qlty_review для OpenCode: машинный
// алгоритмический ревью (qlty check/smells --upstream, нативная строковая
// дельта против upstream). Тонкая регистрация — вся логика
// в ../lib/qlty-review (тестируется отдельно). Ниша: пре-пуш фаза
// девелопера и верификация ворктри ревьювером (ADR-063 — CI видит только
// запушенную дельту; незакоммиченный хвост и untracked в тул попадают).
// Санкция владельца: «тулу в опенкоде плагином... газ»
// (задача 20261106182052-k2orqlz).

import { Plugin } from "@opencode/plugin"
import { runReview, type ReviewInput } from "../lib/qlty-review"
import { directoryHint, resolveToolDirectory, type DirectoryResolution } from "../lib/qlty-review-directory"

interface ReviewToolInput {
  scope: "diff" | "commit"
  directory?: string
  commit?: string
  upstream?: string
  paths?: string[]
  level?: "note" | "low" | "medium" | "high"
}

export default Plugin.define({
  id: "qlty-review",
  async setup(ctx) {
    // The plugin session domain resolves the caller's directory through the
    // platform's own discovery/auth — no service-registry path to drift.
    const getSessionDirectory = async (sessionID: string): Promise<string> => {
      const info = await ctx.session.get({ sessionID })
      return info.location.directory
    }
    await ctx.tool.transform((editor) => {
      editor.namespace({
        name: "qlty",
        description:
          "Algorithmic machine review on the qlty engine: linter plugins + smells, a native line-level delta against upstream. Independent of gh.",
      })
      editor.add({
        name: "review",
        description:
          "Machine qlty review of a diff or a commit: qlty check/smells --upstream — findings only in changed lines (a file's pre-existing baseline debt is not shown; the uncommitted tail and untracked files are part of the delta). Attribution format [plugin:rule] path:line (level) — message; a whole-file finding without region.startLine — path (line unknown) (level). Returns a markdown report. The default level low cuts the note noise, but cut note findings are counted in the verdict (hidden note: N, fmt: M) — a formatter finding never yields a silently clean verdict.",
        input: {
          type: "object",
          properties: {
            scope: {
              type: "string",
              enum: ["diff", "commit"],
              description:
                "diff — the working copy against upstream (the branch delta + untracked + the uncommitted tail); commit — the delta of one commit against its parent (a run over the working copy).",
            },
            directory: {
              type: "string",
              description:
                "Path to the qlty repo. Defaults to the calling agent session's directory (or its `repo/` child when the session dir is not a git root, then the server cwd as a last resort); pass this to review a repo other than the session's or when the session runs in a repo subdirectory.",
            },
            commit: {
              type: "string",
              description: "Commit SHA/ref for scope=commit.",
            },
            upstream: {
              type: "string",
              description: "The base ref for the line-level delta (its merge-base is the run's base). Default origin/master.",
            },
            paths: {
              type: "array",
              items: { type: "string" },
              description: "Glob path filter (*, **, ?). Empty — all changed paths.",
            },
            level: {
              type: "string",
              enum: ["note", "low", "medium", "high"],
              description:
                "Finding threshold: note — show everything; low — cuts SARIF-note (default); medium/high — keep only SARIF-error (warning/error are not distinguished in SARIF by source severity, error is never cut). Cut note findings are still reported in the verdict as 'hidden note: N (fmt: M)' — use level note to see them in full.",
            },
          },
          required: ["scope"],
          additionalProperties: false,
        },
        options: { namespace: "qlty", codemode: true },
        execute: async (input, context) => {
          const i = input as ReviewToolInput
          let resolved: DirectoryResolution | undefined
          try {
            resolved = await resolveToolDirectory({
              explicit: i.directory,
              sessionID: context.sessionID,
              sessionDirectory: getSessionDirectory,
              cwd: process.cwd(),
            })
            const dir = resolved.directory
            await context.progress({ status: `qlty_review: git+check/smells in ${dir}` })
            const req: ReviewInput = {
              scope: i.scope,
              directory: dir,
              upstream: i.upstream,
              commit: i.commit,
              paths: i.paths,
              level: i.level,
            }
            const r = await runReview(req)
            await context.progress({
              status: `qlty_review: ${r.delta} delta + ${r.smells} smells`,
            })
            return { content: r.markdown }
          } catch (e) {
            const msg = e instanceof Error ? e.message : String(e)
            return { content: `qlty_review: error — ${msg}${resolved ? directoryHint(resolved) : ""}` }
          }
        },
      })
    })
  },
})

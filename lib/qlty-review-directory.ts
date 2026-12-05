// lib/qlty-review-directory.ts — directory resolution for qlty_review. The
// tool runs inside the opencode server process, so process.cwd() is the
// server's start directory, not the calling agent's session. An explicit
// directory always wins; otherwise the session's own directory is used,
// with its `repo/` child as the factory-worktree fallback.

import { existsSync } from "node:fs"
import { join } from "node:path"

export type DirectorySource = "explicit" | "session" | "session-repo" | "cwd"

export interface DirectoryResolution {
  directory: string
  source: DirectorySource
  sessionDir: string | null
}

export interface ResolveParams {
  /** Explicit tool argument — highest priority. */
  explicit?: string
  /** location.directory from the live session (plugin session.get). */
  sessionDir?: string | null
  /** Last-resort directory — the server process cwd. */
  cwd: string
  /** Injectable git-root check (a clone has a .git dir, a worktree a .git file). */
  gitRoot?: (dir: string) => boolean
}

const isGitRoot = (dir: string): boolean => existsSync(join(dir, ".git"))

export function resolveReviewDirectory(params: ResolveParams): DirectoryResolution {
  if (params.explicit) {
    return { directory: params.explicit, source: "explicit", sessionDir: params.sessionDir ?? null }
  }
  const gitRoot = params.gitRoot ?? isGitRoot
  const sessionDir = params.sessionDir ?? null
  if (sessionDir) {
    if (gitRoot(sessionDir)) return { directory: sessionDir, source: "session", sessionDir }
    const child = join(sessionDir, "repo")
    if (gitRoot(child)) return { directory: child, source: "session-repo", sessionDir }
  }
  return { directory: params.cwd, source: "cwd", sessionDir }
}

/** The failure hint — names the session dir and the way to point at another repo. */
export function directoryHint(resolution: DirectoryResolution): string {
  if (resolution.source === "explicit") return ""
  return ` — session directory: ${resolution.sessionDir ?? "unknown"}; pass directory=<path> explicitly to point at another repo`
}

export interface ToolDirectoryParams {
  /** Explicit tool argument — skips the session lookup entirely. */
  explicit?: string
  sessionID: string
  /** Platform-native session lookup (plugin `ctx.session.get`); no manual REST. */
  sessionDirectory: (sessionID: string) => Promise<string>
  cwd: string
  /** Injectable git-root check, forwarded to the resolver. */
  gitRoot?: (dir: string) => boolean
}

/**
 * Resolve the tool directory, failing loudly when the platform cannot report
 * the session — a silent fallback to cwd would restore the original bug.
 */
export async function resolveToolDirectory(params: ToolDirectoryParams): Promise<DirectoryResolution> {
  if (params.explicit) {
    return { directory: params.explicit, source: "explicit", sessionDir: null }
  }
  try {
    const sessionDir = await params.sessionDirectory(params.sessionID)
    return resolveReviewDirectory({ sessionDir, cwd: params.cwd, gitRoot: params.gitRoot })
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    throw new Error(
      `session lookup failed (${params.sessionID}): ${msg}; pass directory=<path> explicitly to point at the target repo`,
    )
  }
}

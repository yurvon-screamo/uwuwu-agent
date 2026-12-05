// lib/qlty-review-directory.ts — directory resolution for qlty_review. The
// tool runs inside the opencode server process, so process.cwd() is the
// server's start directory, not the calling agent's session. An explicit
// directory always wins; otherwise the session's own directory is used,
// with its `repo/` child as the factory-worktree fallback.

import { existsSync, readFileSync } from "node:fs"
import { homedir } from "node:os"
import { join } from "node:path"

const SERVICE_REG = join(homedir(), ".local/state/opencode/service.json")

export type DirectorySource = "explicit" | "session" | "session-repo" | "cwd"

export interface DirectoryResolution {
  directory: string
  source: DirectorySource
  sessionDir: string | null
}

export interface ResolveParams {
  /** Explicit tool argument — highest priority. */
  explicit?: string
  /** location.directory from the live session (REST /session/{id}). */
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

interface ServiceReg {
  url?: string
  password?: string
}

interface SessionResponse {
  data?: { location?: { directory?: unknown } }
  location?: { directory?: unknown }
}

export interface SessionLookupDeps {
  /** Read+parse the service registry; injectable in tests. */
  service?: () => ServiceReg | null
  /** GET JSON from the opencode REST API; injectable in tests. */
  get?: (url: string, auth: string) => Promise<unknown>
}

/** Read the calling session's directory from the live opencode REST API. */
export async function readSessionDirectory(sessionID: string, deps: SessionLookupDeps = {}): Promise<string | null> {
  try {
    const readService = deps.service ?? (() => JSON.parse(readFileSync(SERVICE_REG, "utf-8")) as ServiceReg)
    const reg = readService()
    if (!reg) return null
    const base = `${(reg.url ?? "").replace("0.0.0.0", "127.0.0.1")}/api`
    const auth = `Basic ${Buffer.from(`opencode:${reg.password ?? ""}`).toString("base64")}`
    const get =
      deps.get ??
      (async (url: string, authorization: string) => {
        const res = await fetch(url, { headers: { authorization } })
        return await res.json()
      })
    const response = (await get(`${base}/session/${sessionID}`, auth)) as SessionResponse | null
    const directory = response?.data?.location?.directory ?? response?.location?.directory
    return typeof directory === "string" && directory !== "" ? directory : null
  } catch {
    return null
  }
}

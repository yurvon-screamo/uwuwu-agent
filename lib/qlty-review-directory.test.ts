// qlty-review-directory.test.ts — resolved directory of qlty_review: the
// explicit argument wins, otherwise the session directory is used, with its
// `repo/` child as the factory-worktree fallback and cwd as the last resort.
// External dependencies (REST, git-root check) are injected — no live server.

import { describe, expect, test } from "bun:test"
import {
  directoryHint,
  readSessionDirectory,
  resolveReviewDirectory,
  type DirectoryResolution,
} from "./qlty-review-directory"

const gitRoot = (dirs: string[]) => (dir: string) => dirs.includes(dir)

describe("resolveReviewDirectory — приоритет каталогов", () => {
  test("явный directory сильнее каталога сессии", () => {
    const r = resolveReviewDirectory({
      explicit: "/other/repo",
      sessionDir: "/session",
      cwd: "/server",
      gitRoot: gitRoot(["/session", "/other/repo"]),
    })
    expect(r).toEqual({ directory: "/other/repo", source: "explicit", sessionDir: "/session" })
  })

  test("каталог сессии, если он git-корень (сессия прямо в репо)", () => {
    const r = resolveReviewDirectory({
      sessionDir: "/worktree",
      cwd: "/server",
      gitRoot: gitRoot(["/worktree"]),
    })
    expect(r).toEqual({ directory: "/worktree", source: "session", sessionDir: "/worktree" })
  })

  test("ребёнок repo/, если каталог сессии — корень env (до #1975)", () => {
    const r = resolveReviewDirectory({
      sessionDir: "/env/1991",
      cwd: "/server",
      gitRoot: gitRoot(["/env/1991/repo"]),
    })
    expect(r).toEqual({ directory: "/env/1991/repo", source: "session-repo", sessionDir: "/env/1991" })
  })

  test("cwd — последний фолбэк, каталог сессии сохранён в откате", () => {
    const r = resolveReviewDirectory({
      sessionDir: "/not-a-repo",
      cwd: "/home/yurvon",
      gitRoot: () => false,
    })
    expect(r).toEqual({ directory: "/home/yurvon", source: "cwd", sessionDir: "/not-a-repo" })
  })

  test("без каталога сессии — cwd", () => {
    const r = resolveReviewDirectory({ cwd: "/server", gitRoot: () => true })
    expect(r).toEqual({ directory: "/server", source: "cwd", sessionDir: null })
  })

  test("не-git каталог сессии не берётся, даже если cwd git-корень", () => {
    const r = resolveReviewDirectory({
      sessionDir: "/not-a-repo",
      cwd: "/server",
      gitRoot: (dir: string) => dir === "/server",
    })
    expect(r.source).toBe("cwd")
    expect(r.directory).toBe("/server")
  })
})

describe("directoryHint — текст отказа", () => {
  const resolution = (source: DirectoryResolution["source"], sessionDir: string | null): DirectoryResolution => ({
    directory: "/x",
    source,
    sessionDir,
  })

  test("явный directory — подсказки нет (путь уже в ошибке git)", () => {
    expect(directoryHint(resolution("explicit", "/session"))).toBe("")
  })

  test("дефолт: подсказка называет каталог сессии и параметр", () => {
    const hint = directoryHint(resolution("cwd", "/env/1991"))
    expect(hint).toContain("session directory: /env/1991")
    expect(hint).toContain("pass directory=<path>")
  })

  test("неизвестный каталог сессии — честный unknown", () => {
    expect(directoryHint(resolution("cwd", null))).toContain("session directory: unknown")
  })
})

describe("readSessionDirectory — живой REST-ответ", () => {
  test("location.directory внутри data (формат opencode)", async () => {
    const dir = await readSessionDirectory("ses_1", {
      service: () => ({ url: "http://127.0.0.1:49374", password: "pw" }),
      get: async () => ({ data: { location: { directory: "/env/1991" } } }),
    })
    expect(dir).toBe("/env/1991")
  })

  test("плоский location.directory тоже читается", async () => {
    const dir = await readSessionDirectory("ses_1", {
      service: () => ({ url: "http://127.0.0.1:49374", password: "pw" }),
      get: async () => ({ location: { directory: "/worktree" } }),
    })
    expect(dir).toBe("/worktree")
  })

  test("адрес и авторизация: 0.0.0.0 → 127.0.0.1, Basic opencode:password", async () => {
    let url = ""
    let auth = ""
    await readSessionDirectory("ses_1", {
      service: () => ({ url: "http://0.0.0.0:49374", password: "pw" }),
      get: async (u, a) => {
        url = u
        auth = a
        return { data: { location: { directory: "/worktree" } } }
      },
    })
    expect(url).toBe("http://127.0.0.1:49374/api/session/ses_1")
    expect(auth).toBe(`Basic ${Buffer.from("opencode:pw").toString("base64")}`)
  })

  test("нет поля directory → null (фолбэк на cwd)", async () => {
    const dir = await readSessionDirectory("ses_1", {
      service: () => ({ url: "http://127.0.0.1:49374", password: "pw" }),
      get: async () => ({ data: { location: {} } }),
    })
    expect(dir).toBeNull()
  })

  test("сбой чтения реестра → null, не исключение", async () => {
    const dir = await readSessionDirectory("ses_1", {
      service: () => {
        throw new Error("service.json missing")
      },
    })
    expect(dir).toBeNull()
  })
})

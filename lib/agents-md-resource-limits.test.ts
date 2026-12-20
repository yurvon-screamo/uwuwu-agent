// agents-md-resource-limits.test.ts — пин клаузы лимита тяжёлых прогонов
// в AGENTS.md (#2794): дочерние процессы агента делят cgroup с
// opencode-serve; тяжёлые прогоны — под `ulimit -v` + `timeout`.
// Статический тест: файл читается локально, сети нет.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const agentsMd = readFileSync(join(import.meta.dir, "..", "AGENTS.md"), "utf8")

describe("AGENTS.md — лимит тяжёлых прогонов (#2794)", () => {
  test("тяжёлые прогоны идут под ulimit -v + timeout, не безлимитно", () => {
    expect(agentsMd).toContain("ulimit -v")
    expect(agentsMd).toContain("OOM-kills opencode-serve")
  })
})

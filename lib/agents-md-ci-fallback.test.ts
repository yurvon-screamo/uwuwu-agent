// agents-md-ci-fallback.test.ts — пин оговорок фолбэка наблюдения CI
// (#2843): `gt pr checks --required` без required-набора на базовой ветке
// отказывает сразу, а `pr_status` до заполненной PR-ячейки отвечает
// `state=missing` — оба факта обязаны жить в трёх носителях канона,
// где живёт фолбэк-клауза (AGENTS.md, дефы developer и tester).
// Статический тест: файлы читаются локально, сети нет.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")
const carriers = ["AGENTS.md", "agents/developer.md", "agents/tester.md"].map((p) =>
  readFileSync(join(ROOT, p), "utf8"),
)

describe("канон CI-наблюдения: оговорки фолбэка (#2843)", () => {
  test("все три носителя называют отказ gt без required-набора и рабочую форму", () => {
    for (const text of carriers) {
      expect(text).toContain("requires no checks")
      expect(text).toContain("gt pr checks <N> --host <url> --repo <owner>/<repo> --watch")
    }
  })

  test("все три носителя называют state=missing до PR-ячейки", () => {
    for (const text of carriers) {
      expect(text).toContain("`state=missing`")
      expect(text).toContain("`missing`/`foreign` are states alongside `pending`/`deferred`/`open`")
    }
  })
})

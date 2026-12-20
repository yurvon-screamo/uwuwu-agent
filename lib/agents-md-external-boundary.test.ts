// agents-md-external-boundary.test.ts — пин общей клаузы живой пробы
// внешней границы в AGENTS.md (#2795): механизм на внешней границе
// (API исполнителя/opencode, провайдер, внешний сервис) пробуется
// фактическим ответом границы до Result review; новый серверный триггер
// сначала проверяет соседний слой (sticky-retry, bypass-список).
// Статический тест: файл читается локально, сети нет.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const agentsMd = readFileSync(join(import.meta.dir, "..", "AGENTS.md"), "utf8")

describe("AGENTS.md — живая проба внешней границы (#2795)", () => {
  test("общая клауза: external boundary пробуется фактическим ответом до Result review", () => {
    expect(agentsMd).toContain("external boundary")
    expect(agentsMd).toContain("actual boundary response")
    expect(agentsMd).toContain("sticky-retry")
  })
})

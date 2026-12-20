// agents-md-one-clean-comment.test.ts — пин правила одного чистого комментария
// (uwuwu#1740). Правило живёт в AGENTS.md — каноне, который opencode грузит в
// каждую сессию конвейера; новый тул правки/удаления комментария не заводится,
// значит регрессом считается пропажа или ослабление самой клаузы. Тест
// статический: читает файл локально, сети нет (конвенция соседних пинов).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")
const lines = readFileSync(join(ROOT, "AGENTS.md"), "utf8").split(/\r?\n/)
const reportBullet = lines.find((line) => line.startsWith("- reports/questions to the user"))
const oneCleanComment = lines.filter((line) => line.includes("**one clean comment**"))

describe("AGENTS.md — один чистый комментарий на раунд (#1740)", () => {
  test("клауза лежит в существующем пункте о комментариях, а не в новой секции", () => {
    expect(reportBullet).toBeDefined()
    expect(oneCleanComment).toHaveLength(1)
    expect(oneCleanComment[0]).toBe(reportBullet)
  })

  test("состав и перечитка отчёта до одной отправки, пробы — на выделенных строках", () => {
    expect(reportBullet).toContain("compose and reread the whole report before posting")
    expect(reportBullet).toContain("one writing system")
    expect(reportBullet).toContain("no probe or debug lines")
    expect(reportBullet).toContain("probes only on dedicated probe rows")
    expect(reportBullet).toContain("one report = one comment")
  })

  test("после отправки — не более одного исправления reply с пометкой", () => {
    expect(reportBullet).toContain("if a misleading error is found after posting")
    expect(reportBullet).toContain("send one correction as a reply with the marker `Correction:` through `reply_to`")
    expect(reportBullet).toContain("not more than one correction per round")
  })

  test("вопрос другому агенту по задаче — task_ask, решения — владельцу (#2007)", () => {
    expect(reportBullet).toContain("a question to another agent on a task — `task_ask`")
    expect(reportBullet).toContain("tools.uwuwu.task_ask({number, project, role, text, session})")
    expect(reportBullet).toContain("echo $OPENCODE_SESSION_ID")
    expect(reportBullet).toContain("decisions stay with the owner")
  })

  test("длинный отчёт — блоб-маршрут файлом, перенабор не маршрут (#2796)", () => {
    expect(reportBullet).toContain("tens-of-KB report text does not go through the context: draft it as a file in `<env>/scratch`, scan that same file, `blob_put` without data,")
    expect(reportBullet).toContain("`curl -X PUT --data-binary @file '<put_url>'`, then `uwuwu_task_comment({number, project, text_blob: key, session: <your session id>})`")
    expect(reportBullet).toContain("verify with `uwuwu_task_get`")
    expect(reportBullet).toContain("Base64 through the context, a JS template literal and retyping are not routes for the report (#2796)")
    expect(reportBullet).toContain("the scanned file is the file sent as `text_blob`, after the scan the literal is not retyped")
  })

  test("прямой task_comment передаёт session литералом из shell (#2791)", () => {
    expect(reportBullet).toContain("every direct `task_comment` post (inline `text`) passes `session` — the literal from the shell `echo $OPENCODE_SESSION_ID` (a factory-client post without it is refused before writing, #2682)")
  })

  test("прежнее правило канала сохранено, текст клаузы без подмены письменности", () => {
    expect(reportBullet).toContain("**the user does not read your session** — all communication only in uwuwu")
    expect(reportBullet).not.toMatch(/[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af\uf900-\ufaff]/)
  })
})

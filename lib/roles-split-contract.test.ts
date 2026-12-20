// roles-split-contract.test.ts — пин контракта разделения ролей (uwuwu#1630).
// Аналитика формулирует US/UC/NFT-записи в теле задачи, дизайн строит технический
// план против записей, дример переносит записи в спеку по факту AS-IS. Механика
// живёт не в коде, а в методичках и канон-доке, — значит регрессом считается
// правка/удаление самих носителей. Тест статический: читает файлы локально,
// сети нет (конвенция agents-md-user-facing.test.ts).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")

function read(rel: string): string {
  return readFileSync(join(ROOT, rel), "utf8")
}

// Переносы строк в markdown не несут смысла — сводим пробелы, чтобы ловить
// формулировку, а не конкретную обёртку строки.
function flat(s: string): string {
  return s.replace(/\s+/g, " ")
}

const template = flat(read("TASK-TEMPLATE.md"))
const analyst = flat(read("agents/analyst.md"))
const reviewer = flat(read("agents/analyst-reviewer.md"))
const canon = flat(read("AGENTS.md"))
const dreamer = flat(read("agents/dreamer.md"))
const all = [template, analyst, reviewer, canon, dreamer].join(" ")

describe("роль аналитика: записи требований в теле задачи (#1630)", () => {
  test("TASK-TEMPLATE несёт форму записей (ID · рамка · источник) и классы (а)/(б)/(в)", () => {
    expect(template).toContain("Requirement records")
    expect(template).toContain("puts US/UC/NFT records in `## Постановка` as a table (local ID · frame · source)")
    expect(template).toContain("(а) a verbatim owner quote covering the formulation")
    expect(template).toContain("(б) a link to an existing spec record")
    expect(template).toContain("(в) a canon doc with the canon mark when derived")
  })

  test("переходная отсечка — правило без номеров: строка до правила планируется от постановки", () => {
    expect(template).toContain("Rows that left analytics before this rule go as is")
    expect(canon).toContain("a row that left analytics before this rule is planned from the statement")
  })

  test("direct/fast-track формулируют записи из дословного заказа владельца", () => {
    expect(template).toContain("Direct/fast-track rows: the session formulates records from the owner's verbatim order")
  })

  test("analyst.md: записи в Постановке — обязательная рамка feature, запись без источника — дефект волны", () => {
    expect(analyst).toContain("the requirement records table in `## Постановка`")
    expect(analyst).toContain("A record without a source of any class is a wave defect")
  })

  test("analyst.md: названный носитель открывается в сессии до ссылки (#2837)", () => {
    expect(analyst).toContain("A named carrier of a rule (file, section, doc) is opened in this session")
    expect(analyst).toContain("a rule absent from the named carrier is not called canon")
    expect(analyst).toContain("a number or link is not evidence")
  })

  test("analyst-reviewer.md: чек-лист «проверка → дефект»: источники, рамка, поля, склейка — request_changes", () => {
    expect(reviewer).toContain("named carrier opened live")
    expect(reviewer).toContain("An invented requirement, a record without a source")
    expect(reviewer).toContain("the body follows the type's `~/uwuwu-agent/TASK-TEMPLATE.md` skeleton")
    expect(reviewer).toContain("**Filled fields**")
    expect(reviewer).toContain("**Split and merge**")
  })
})

describe("роль дизайна: технический план против записей, трассировка и переходная политика", () => {
  test("канон: требования формулируются в теле, спеку держит TO-BE вне до переноса", () => {
    expect(canon).toContain("formulated as US/UC/NFT records **in the task body**")
    expect(canon).toContain("the dreamer transfers body records into the Design Spec after the AS-IS fact")
  })

  test("трассировка: до переноса локальный ID + номер задачи, влитой код сохраняет локальные ссылки", () => {
    expect(canon).toContain("until transfer: the local ID + the task number")
    expect(canon).toContain("inlaid code keeps its local refs")
  })

  test("строка без таблицы записей (до отсечки) планируется от постановки — не дефект", () => {
    expect(canon).toContain("no records table is not a defect")
  })
})

describe("роль дримера: перенос записей по факту AS-IS", () => {
  test("скан — своя задача, проект — из шапки спавна, не из cwd", () => {
    expect(dreamer).toContain("requirement records transfer (the owner's rule")
    expect(dreamer).toContain("the analyzed session's own task only")
    expect(dreamer).toContain("from the session's spawn header in the dump, never from cwd")
  })

  test("якорь AS-IS проверяется по хосту PR: github и Forgejo/Gitea", () => {
    expect(dreamer).toContain("AS-IS anchor")
    expect(dreamer).toContain("gh pr view <url> --json state")
    expect(dreamer).toContain("gt pr list --host <url> --repo <owner>/<repo> --state all")
    expect(dreamer).toContain("never read a failed check as «not merged»")
  })

  test("суждение переноса: новый глобальный ID, «отменено» вместо правки на месте, дедуп", () => {
    expect(dreamer).toContain("global ID — issued by the server in the insert operation itself")
    expect(dreamer).toContain("a changed formulation → a new record inserted by `docs_insert_row` (new server-issued ID) and the old one → status «отменено» by a point edit")
    expect(dreamer).toContain("an identical formulation exists → skip")
  })

  test("квалификация источника и ключ сопоставления едут в спеке вместе с записью", () => {
    expect(dreamer).toContain("Source qualification travels")
    expect(dreamer).toContain("the spec record's source carries «<project>#<task> <local ID>»")
    expect(dreamer).toContain("example: a task number and US-1")
  })

  test("дисциплина записи: insert одной операцией (#2614), fallback — байтовый пре-имидж, sha256, запрет model-retyped копии", () => {
    expect(dreamer).toContain("The insert itself is ONE operation")
    expect(dreamer).toContain("the operation receipt (issued ID, anchor line, doc_hash before→after) replaces the scripted line-wise pre/post comparison")
    expect(dreamer).toContain("under a byte-exact instrumental pre-image (raw hub blob via")
    expect(dreamer).toContain("sha256-checked against the live blob; a model-retyped copy is not a pre-image")
  })

  test("цитата NFT-1: срез дампа программно, никогда не перенабор, без дампа — пометка источника (#2387)", () => {
    expect(dreamer).toContain("a quote marked «дословно» is cut from the session dump programmatically")
    expect(dreamer).toContain("a slice of the dump, never retyped")
    expect(dreamer).toContain("a record from a task body or comment is not a source for a verbatim quote")
    expect(dreamer).toContain("if no dump exists, mark the quote «по записи» with the record address (проект#номер, коммент id)")
    // #2827: жёсткий шаблон записи из карточки — «по записи: проект#номер, коммент id»
    expect(dreamer).toContain("(по записи: проект#номер, коммент id)")
    expect(dreamer).toContain("without «по записи» and the address the record is not posted")
  })

  test("carve-out поведенческой сверки: записи тела — TO-BE по замыслу, не «поведение без записи»", () => {
    expect(dreamer).toContain("requirement records there are TO-BE by design and are not a defect")
    expect(canon).toContain("code behavior without a record in the spec or the task body")
  })
})

describe("старая семантика устранена из всех носителей (grep-сверка срезов 4)", () => {
  const stale = [
    "a new/changed requirement → a record in the Design Spec",
    "do NOT add the record yourself",
    "reference the record ID in the spec",
    "code behavior without a spec record",
  ]

  test("ни одна из старых формулировок не вернулась", () => {
    for (const phrase of stale) {
      expect(all).not.toContain(phrase)
    }
  })
})

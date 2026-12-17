// adr-naming-canon.test.ts — статический пин канона нейминга ADR в методичках
// (uwuwu#2760, записи UC-1/NFT-1 задачи; канон — ADR-human-readable-names,
// Accepted · 2026-11-20). Простое текстовое правило уже не срабатывало:
// пересборка методички переводом (#1383) вернула предписание нумерации
// `ADR-NNN`, а номерные ADR заводились и после канона, — барьер механический
// (гран «Минимальности», класс #2651). Тест статический: файлы читаются
// локально, сети нет (конвенция incident-registry-slug.test.ts).
import { describe, expect, test } from "bun:test"
import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")

function flat(s: string): string {
  return s.replace(/\s+/g, " ")
}

function read(rel: string): string {
  return readFileSync(join(ROOT, rel), "utf8")
}

// Носители класса: все markdown-методички, которые могут предписать нейминг.
function carriers(): Array<{ rel: string; text: string }> {
  const out: Array<{ rel: string; text: string }> = []
  out.push({ rel: "AGENTS.md", text: read("AGENTS.md") })
  out.push({ rel: "TASK-TEMPLATE.md", text: read("TASK-TEMPLATE.md") })
  for (const name of readdirSync(join(ROOT, "agents")).sort()) {
    if (name.endsWith(".md")) {
      out.push({ rel: `agents/${name}`, text: read(`agents/${name}`) })
    }
  }
  const walk = (dir: string, prefix: string): void => {
    for (const ent of readdirSync(join(ROOT, dir), { withFileTypes: true })) {
      if (ent.isDirectory()) {
        walk(`${dir}/${ent.name}`, `${prefix}${ent.name}/`)
      } else if (ent.name.endsWith(".md")) {
        out.push({ rel: `${prefix}${ent.name}`, text: read(`${dir}/${ent.name}`) })
      }
    }
  }
  walk("skills", "skills/")
  return out
}

// Английские паттерны — дословно. Русские привязаны к контексту ADR
// (та же строка): голое «новый номер» в репо обозначает номера записей
// US/UC/NFT, а не ADR, и как предписание нейминга не красится.
const NUMBERING_EN = /ADR-NNN|next free number/i
const NUMBERING_RU = /(?:следующий|новый|свободный)\s+номер/i

function hasNumberingPrescription(text: string): boolean {
  if (NUMBERING_EN.test(text)) return true
  return text.split("\n").some((line) => /ADR/i.test(line) && NUMBERING_RU.test(line))
}

describe("dreamer.md — пункт ADR несёт слаг-канон (#2760)", () => {
  const body = flat(read("agents/dreamer.md"))

  test("форма имени — ADR-<slug>: <название>", () => {
    expect(body).toContain("create `ADR-<slug>: <название>`")
  })

  test("путь записи — в папку ADR со слаг-именем", () => {
    expect(body).toContain("`uwuwu_docs_write` to `Projects/<proj>/ADR/ADR-<slug>: <название>`")
  })

  test("легаси-оговорка: новые ADR не нумеруются", () => {
    expect(body).toContain("new ADRs are not numbered")
  })
})

describe("методички — нет предписания нумерации новых ADR (#2760)", () => {
  test("ни один носитель не несёт ADR-NNN / next free number / номерной паттерн с ADR", () => {
    const offenders = carriers()
      .filter((c) => hasNumberingPrescription(c.text))
      .map((c) => c.rel)
    expect(offenders).toEqual([])
  })
})

// direct-order-contract.test.ts — пин контракта прямого заказа (uwuwu#1896).
// Намерение «это директ» терялось между заказом владельца и заведением
// строки: п.10 методички девелопента велит «сначала создай задачу», ни
// словом не упоминая direct, — прямой заказ молча уходил в полный пайп
// (4+ случая в транскриптах сессий, живой артефакт — true-washing
// #1894/#1895, 03.12.2026). Носитель правила в методичке — клауза в п.10;
// снос формулировки — тест красный до мержа. Второй носитель правила —
// описания тулзы task_create в сервере, их держит ржавый пин
// tools_pins_tests::task_create_direct_contract_pin.
// Статический тест: файл читается локально, сети нет (конвенция
// roles-split-contract.test.ts).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")

// Переносы строк в markdown не несут смысла — сводим пробелы, чтобы ловить
// формулировку, а не конкретную обёртку строки.
const developer = readFileSync(join(ROOT, "agents/developer.md"), "utf8").replace(
  /\s+/g,
  " ",
)

describe("контракт прямого заказа в методичке девелопента (#1896)", () => {
  test("п.10: прямой заказ владельца → direct: true; не уверен — переспроси до create", () => {
    expect(developer).toContain("owner order «here and now» → `direct: true`")
    expect(developer).toContain("ask the owner before create")
  })
})

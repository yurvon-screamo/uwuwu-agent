// agents-md-wide-output.test.ts — пин правила широкой выдачи shell-команд
// (uwuwu#2303). Правило живёт в AGENTS.md — каноне, который opencode грузит в
// каждую сессию до первой shell-команды; механического барьера нет, значит
// регрессом считается пропажа или ослабление самой клаузы. Тест статический:
// читает файл локально, сети нет (конвенция соседних пинов).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")
const lines = readFileSync(join(ROOT, "AGENTS.md"), "utf8").split(/\r?\n/)
const wideBullet = lines.filter((line) => line.includes("редиректом в файл до запуска"))
const startIdx = lines.findIndex((line) => line.startsWith("## Start and working rules"))
const mcpIdx = lines.findIndex((line) => line.startsWith("## MCP uwuwu"))

describe("AGENTS.md — широкая выдача в файл до запуска (#2303)", () => {
  test("клауза — единственный пункт в конце Start and working rules, перед MCP", () => {
    expect(wideBullet).toHaveLength(1)
    const idx = lines.indexOf(wideBullet[0])
    expect(idx).toBeGreaterThan(startIdx)
    expect(idx).toBeLessThan(mcpIdx)
    // последний содержательный пункт раздела: между ним и ## MCP только пустая строка
    expect(lines.slice(idx + 1, mcpIdx).every((line) => line.trim() === "")).toBe(true)
  })

  test("широкую выдачу — редирект в файл до запуска, в контекст только сводка", () => {
    expect(wideBullet[0]).toContain("Команда с непредсказуемо большим выводом")
    expect(wideBullet[0]).toContain("(`qlty --all`, `strings`/`grep` по бинарникам и `node_modules`, логи, дампы)")
    expect(wideBullet[0]).toContain("(`> <файл> 2>&1`)")
    expect(wideBullet[0]).toContain("в контекст возвращается только сводка по файлу (`tail`, `grep`), не вывод целиком")
  })

  test("для фонового прогона редирект обязателен без исключений", () => {
    expect(wideBullet[0]).toContain("Для фонового прогона (`background: true`) редирект обязателен без исключений")
  })

  test("узкий вопрос без файла: сначала счётчик, затем окно по ширине совпадения", () => {
    expect(wideBullet[0]).toContain("сначала `grep -c` (число совпадений)")
    expect(wideBullet[0]).toContain("окно по ширине совпадения (`grep -oE` в сотни знаков или `cut -c1-300`)")
    expect(wideBullet[0]).toContain("`head` режет число строк, не длину строки")
  })

  test("потолок tool_output автоусечением не считается", () => {
    expect(wideBullet[0]).toContain("Потолок `tool_output` (1 МиБ) автоусечением не считается, полагаться на него нельзя")
  })
})

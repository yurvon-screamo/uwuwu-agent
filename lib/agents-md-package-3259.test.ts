// agents-md-package-3259.test.ts — статические пины клауз пакета правок
// инструкций uwuwu#3259 в AGENTS.md (по образцу #2843,
// agents-md-ci-fallback.test.ts). Файлы читаются локально, сети нет.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..")
const agents = readFileSync(join(ROOT, "AGENTS.md"), "utf8")

describe("AGENTS.md — пакет инструкций uwuwu#3259", () => {
  test("вывод об окружении не по одному инструменту (uwuwu#2999)", () => {
    expect(agents).toContain("probing the subject itself with a second independent tool")
    expect(agents).toContain("A negative conclusion by one tool is «not confirmed», not «no»")
  })

  test("pr_status — объект (uwuwu#3046), blob-маршрут вики (uwuwu#3180)", () => {
    expect(agents).toContain("`pr_status` is an object too")
    expect(agents).toContain("`content_blob` / `line_blob` / `new_blob`")
  })

  test("ulimit -v не ставится на браузер и JS/Wasm (uwuwu#3076)", () => {
    expect(agents).toContain("`ulimit -v` is not set on runs that spawn a browser (Playwright, chromedriver, CDP smokes)")
  })

  test("скан при недоступном чекауте (uwuwu#3045), task-env в ручной сессии (uwuwu#3068)", () => {
    expect(agents).toContain("the text is written without the scan and the report names it")
    expect(agents).toContain("`bash ~/uwuwu-agent/server/ops/task-env.sh <N>`")
    expect(agents).toContain("Done (close) for registration rows")
  })

  test("аналитик вне фабрики (uwuwu#3269), ретайтл при расщеплении (uwuwu#2956), «в проде не действует» (uwuwu#3321)", () => {
    expect(agents).toContain("the factory spawns no analyst after create")
    expect(agents).toContain("девелопер на Design переименовывает свою строку тем же ходом")
    expect(agents).toContain("«В проде не действует до <действие>»")
  })
})

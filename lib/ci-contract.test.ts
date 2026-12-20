// ci-contract.test.ts — пин контракта .github/workflows/ci.yml после
// возврата автоматического CI (задача uwuwu#2314, поглощает #1359):
// конвенция «текст воркфлоу = контракт» (ADR-097).
//
// С 11.12.2026: авто-триггеры pull_request + push(master) возвращены,
// deploy-джоба снесена (деплой — Railway GitHub-интеграция, #1211;
// старая формула мертва с 17.11 и давала бы двойной деплой).
// Пинится поведение, а не вкусовщина:
//  - триггеры pull_request/push/workflow_dispatch на месте;
//  - deploy-джобы и server_deploy в воркфлоу нет;
//  - фильтр путей включает rust для доков, читаемых пинами prompt_carrier;
//  - агрегатор «CI» держит прежний needs — required-контекст ADR-063
//    (с #2362 в needs добавлена job `ui` — wasm-UI крейт server/ui).
//  - changes публикует область ui (server/ui/**, server/Dockerfile).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const CI_PATH = join(import.meta.dir, "..", ".github", "workflows", "ci.yml")

/** Блок job-а верхнего уровня: от строки `  <job>:` до следующего job-а
 * (та же глубина отступа) или конца файла. */
function jobBlock(src: string, job: string): string {
  const lines = src.split("\n")
  const header = `  ${job}:`
  const start = lines.indexOf(header)
  if (start === -1) return ""
  const rest = lines.slice(start + 1)
  const end = rest.findIndex((line) => line.length > 0 && !line.startsWith("    ") && line.startsWith("  ") && !line.startsWith("   "))
  return rest.slice(0, end === -1 ? rest.length : end).join("\n")
}

/** value последнего `key: value` (или `- key: value`), найденного в блоке. */
function lastMapping(block: string, key: string): string | null {
  const m = [...block.matchAll(new RegExp(`[- ]*\\b${key}: *(.+)$`, "gm"))]
  return m.length ? m[m.length - 1][1].trim() : null
}

const src = readFileSync(CI_PATH, "utf8")
const changes = jobBlock(src, "changes")
const deploy = jobBlock(src, "deploy")
const aggregator = jobBlock(src, "CI")
const pluginsJob = jobBlock(src, "plugins")

describe("ci.yml — контракт автоматического CI (uwuwu#2314)", () => {
  test("триггеры: pull_request, push в master и ручной dispatch", () => {
    const on = src.slice(src.indexOf("\non:\n"), src.indexOf("\npermissions:"))
    expect(on).toContain("pull_request:")
    expect(on).toContain("push:")
    expect(on).toContain("- master")
    expect(on).toContain("workflow_dispatch:")
  })

  test("шапки временного отключения нет", () => {
    expect(src).not.toContain("ВРЕМЕННО ОТКЛЮЧЕН")
    expect(src).not.toContain("биллинг Actions исчерпан")
  })

  test("deploy-джобы нет — деплой только Railway-интеграцией (#1211)", () => {
    expect(deploy).toBe("")
    expect(src).not.toContain("server_deploy")
    expect(src).not.toContain("railway up")
    expect(src).not.toContain("RAILWAY_TOKEN")
  })

  test("changes публикует ровно rust/plugins/stand/scripts/ui/designsync", () => {
    for (const name of ["rust", "plugins", "stand", "scripts", "ui", "designsync"]) {
      const expr = [name, ": ${{ steps.areas.outputs.", name, " }}"].join("")
      expect(changes).toContain(expr)
    }
  })

  test("доки-носители пинов prompt_carrier включают rust-область", () => {
    // Пины читают AGENTS.md, TASK-TEMPLATE.md, opencode.json, agents/*.md
    // и skills/rules-qlty/SKILL.md — на docs-PR без этой ветки rust-джоба
    // скипается и пины в CI не бегают (хвост #1359 из ревью #1948).
    // AGENTS.md/agents/*/TASK-TEMPLATE.md читают также lib/*-contract тесты
    // (plugins-джоба) — без plugins-области PR #828 смержился с красным
    // master-push (#2641).
    expect(changes).toContain("AGENTS.md|agents/*|TASK-TEMPLATE.md) rust=true; plugins=true")
    expect(changes).toContain("opencode.json) rust=true")
    expect(changes).toContain("skills/rules-qlty/SKILL.md) rust=true; scripts=true; plugins=true")
  })

  test("остаток класса lib-носителей включает plugins-область (#2651)", () => {
    // relay-deploy-contract читает корневой Dockerfile, .gitattributes,
    // server/ops/relay/* и обходит всё дерево *.sh; engineer-egui-skill —
    // skills/engineer-egui/**; dockerfile-cache-mounts — server/Dockerfile.
    // server/ui/* остаётся только ui (негативный пин — логика-тест, C1 ревью №1).
    expect(changes).toContain("server/Dockerfile) ui=true; plugins=true")
    expect(changes).toContain("server/ui/*) ui=true")
    expect(changes).not.toContain("server/ui/*|server/Dockerfile) ui=true")
    expect(changes).toContain("Dockerfile|.gitattributes) plugins=true")
    expect(changes).toContain("server/ops/relay/*) plugins=true")
    expect(changes).toContain("skills/engineer-egui/*) scripts=true; plugins=true")
    // adr-naming-canon.test.ts читает skills/**/*.md — ветка *.md дословно
    // (паттерн case накрывает вложенные .md, не-md файлы скиллов не ловит).
    expect(changes).toContain("skills/*.md) scripts=true; plugins=true")
    expect(changes).toContain("*.sh) plugins=true")
  })

  test("агрегатор «CI» держит прежний needs — required-контекст ADR-063", () => {
    expect(lastMapping(aggregator, "needs")).toBe(
      "[changes, fmt, rust, plugins, stand-shell, stand-prepare, stand-e2e, scripts-shell, design-sync, ui, qlty, migration-number-gate, sweep-merged-branches-test]",
    )
  })

  test("джоба plugins (bun) исполняет тесты плагинов sticky-retry (#2818)", () => {
    const runs = [...pluginsJob.matchAll(/^\s+run:\s*(.+)$/gm)].map(m => m[1].trim())
    const testRun = runs.find(cmd => cmd.startsWith("bun test"))
    expect(testRun).toBeDefined()
    const roots = (testRun ?? "").replace(/^bun test\s*/, "").split(/\s+/)
    expect(roots).toContain("lib/")
    expect(roots).toContain("plugins/sticky-retry/")
  })

  test("tsconfig плагинов типизирует тесты sticky-retry (#2818)", () => {
    const tsconfig = readFileSync(
      join(import.meta.dir, "..", "plugins", "tsconfig.json"),
      "utf8",
    )
    expect(tsconfig).toContain('"sticky-retry/*.test.ts"')
  })
})

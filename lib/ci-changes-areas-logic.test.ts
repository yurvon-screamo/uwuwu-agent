// ci-changes-areas-logic.test.ts — исполнительная проверка логики шага
// «Diff → области» из .github/workflows/ci.yml (задача uwuwu#2314).
// Пин ci-contract.test.ts защищает текст воркфлоу; этот тест защищает
// поведение: shell-скрипт шага извлекается из ci.yml и исполняется
// в git-песочнице на реальных диффах. Пин поймает удаление блока,
// этот тест — сломанную логику внутри (кривой case-паттерн, потерянная
// ветка фильтра). Сети нет: только локальный git + bash.
import { describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdtempSync, rmSync, writeFileSync, mkdirSync, readFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

const CI_PATH = join(import.meta.dir, "..", ".github", "workflows", "ci.yml")

/** Тело run-блока шага «Diff → области» (единственного с id: areas). */
function areasScript(src: string): string {
  const nameIdx = src.indexOf("- name: Diff → области")
  if (nameIdx === -1) return ""
  const runIdx = src.indexOf("run: |", nameIdx)
  if (runIdx === -1) return ""
  const lines = src.slice(runIdx + "run: |".length).split("\n")
  const body: string[] = []
  for (const line of lines.slice(1)) {
    if (line.trim() === "") {
      body.push("")
      continue
    }
    if (/^ {10,}/.test(line)) body.push(line.slice(10))
    else break
  }
  return body.join("\n")
}

const src = readFileSync(CI_PATH, "utf8")
const script = areasScript(src)

const BASE_FILES = [
  "server/crates/demo/src/lib.rs",
  "server/ops/stand/demo.sh",
  "lib/demo.ts",
  "AGENTS.md",
  "agents/developer.md",
  "TASK-TEMPLATE.md",
  "opencode.json",
  "skills/rules-qlty/SKILL.md",
  "skills/rules-test-rule/SKILL.md",
  ".github/workflows/ci.yml",
  "README.md",
]

/** Git-песочница: репо с базовым коммитом и origin/master-указателем на него. */
function sandbox(): string {
  const dir = mkdtempSync(join(tmpdir(), "ci-areas-logic-"))
  const git = (args: string[]): string => {
    const r = spawnSync("git", args, { cwd: dir, stdio: "pipe" })
    if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr.toString()}`)
    return r.stdout.toString()
  }
  git(["init", "-b", "master"])
  git(["config", "user.email", "test@test"])
  git(["config", "user.name", "test"])
  for (const p of BASE_FILES) {
    mkdirSync(join(dir, p, ".."), { recursive: true })
    writeFileSync(join(dir, p), "base\n")
  }
  git(["add", "-A"])
  git(["commit", "-m", "base"])
  git(["update-ref", "refs/remotes/origin/master", "HEAD"])
  return dir
}

/** Коммит одной правки поверх HEAD. */
function commit(dir: string, path: string, content: string): void {
  const p = join(dir, path)
  mkdirSync(p.slice(0, p.lastIndexOf("/")), { recursive: true })
  writeFileSync(p, content)
  const add = spawnSync("git", ["add", "-A"], { cwd: dir, stdio: "pipe" })
  if (add.status !== 0) throw new Error(`git add: ${add.stderr.toString()}`)
  const c = spawnSync("git", ["commit", "-m", `touch ${path}`], { cwd: dir, stdio: "pipe" })
  if (c.status !== 0) throw new Error(`git commit: ${c.stderr.toString()}`)
}

/** Прогон скрипта шага с заданным событием; возвращает outputs (GITHUB_OUTPUT). */
function runStep(dir: string, eventName: string): Record<string, string> {
  const outFile = join(dir, "github_output")
  writeFileSync(outFile, "")
  const r = spawnSync("bash", ["-c", script], {
    cwd: dir,
    env: { ...process.env, GITHUB_EVENT_NAME: eventName, GITHUB_OUTPUT: outFile },
    stdio: "pipe",
  })
  if (r.status !== 0) throw new Error(`step failed: ${r.stderr.toString()}`)
  const outputs: Record<string, string> = {}
  for (const line of readFileSync(outFile, "utf8").split("\n")) {
    const m = line.match(/^(.+)=(.*)$/)
    if (m) outputs[m[1]] = m[2]
  }
  return outputs
}

function withSandbox(fn: (dir: string) => void): void {
  const dir = sandbox()
  try {
    fn(dir)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

describe("ci.yml changes — логика областей исполняется (git-песочница)", () => {
  test("шаг «Diff → области» извлекается из ci.yml — носитель логики жив, server_deploy нет", () => {
    expect(script).toContain('GITHUB_EVENT_NAME" = "push"')
    expect(script).not.toContain("server_deploy")
    expect(Object.keys(runOne("README.md", "changed\n", "pull_request")).sort()).toEqual([
      "designsync",
      "plugins",
      "rust",
      "scripts",
      "stand",
      "ui",
    ])
  })

  test("pull_request: правка server/crates/** → rust=true, остальное false", () => {
    const out = runOne("server/crates/demo/src/lib.rs", "changed\n", "pull_request")
    expect(out).toEqual({ rust: "true", plugins: "false", stand: "false", scripts: "false", ui: "false", designsync: "false" })
  })

  test("pull_request: доки-носители пинов prompt_carrier → rust=true; носители lib-contract → ещё plugins=true (#2641)", () => {
    for (const path of ["agents/developer.md", "AGENTS.md", "TASK-TEMPLATE.md"]) {
      const out = runOne(path, "changed\n", "pull_request")
      expect(out.rust).toBe("true")
      expect(out.plugins).toBe("true")
    }
    const oc = runOne("opencode.json", "changed\n", "pull_request")
    expect(oc.rust).toBe("true")
    expect(oc.plugins).toBe("false")
  })

  test("pull_request: skills/rules-qlty → rust=true, scripts=true и plugins=true (#2760)", () => {
    const out = runOne("skills/rules-qlty/SKILL.md", "changed\n", "pull_request")
    expect(out.rust).toBe("true")
    expect(out.scripts).toBe("true")
    // adr-naming-canon.test.ts читает skills/**/*.md — без plugins-области
    // расхождение видно только на master-push (#2641).
    expect(out.plugins).toBe("true")
  })

  test("pull_request: прочие скиллы (.md) → scripts+plugins (#2760)", () => {
    const out = runOne("skills/rules-test-rule/SKILL.md", "changed\n", "pull_request")
    expect(out.scripts).toBe("true")
    expect(out.plugins).toBe("true")
    expect(out.rust).toBe("false")
  })

  test("pull_request: не-md файл скилла → только scripts, без plugins (#2760, C1 #2651)", () => {
    const out = runOne("skills/stageshow/assets/x.png", "changed\n", "pull_request")
    expect(out.scripts).toBe("true")
    expect(out.plugins).toBe("false")
  })

  test("pull_request: lib/** → plugins; README → все false", () => {
    expect(runOne("lib/demo.ts", "changed\n", "pull_request").plugins).toBe("true")
    expect(runOne("README.md", "changed\n", "pull_request")).toEqual({
      rust: "false",
      plugins: "false",
      stand: "false",
      scripts: "false",
      ui: "false",
      designsync: "false",
    })
  })

  test("pull_request: правка server/ui/** → только ui (#2362); server/Dockerfile → ui+plugins (#2651 C1)", () => {
    const uiOut = runOne("server/ui/src/lib.rs", "changed\n", "pull_request")
    expect(uiOut.ui).toBe("true")
    expect(uiOut.rust).toBe("false")
    // Негативный пин C1 (#2651): ui-правки без Dockerfile не триггерят plugins.
    expect(uiOut.plugins).toBe("false")
    const dockerOut = runOne("server/Dockerfile", "changed\n", "pull_request")
    expect(dockerOut.ui).toBe("true")
    expect(dockerOut.rust).toBe("false")
    // dockerfile-cache-mounts.test.ts читает server/Dockerfile — lib-пины обязаны ехать.
    expect(dockerOut.plugins).toBe("true")
  })

  test("pull_request: носители остатка класса lib-пинов → plugins=true (#2651)", () => {
    // relay-deploy-contract: корень Dockerfile, .gitattributes, relay/entrypoint.sh;
    // engineer-egui-skill: весь skills/engineer-egui/** (scripts+plugins).
    const cases: Array<[string, Record<string, string>]> = [
      ["Dockerfile", { plugins: "true" }],
      [".gitattributes", { plugins: "true" }],
      ["server/ops/relay/entrypoint.sh", { plugins: "true" }],
      // Сам файл-ловушка relay-пина (existsSync=false): его появление в PR
      // обязано триггерить plugins, иначе красный пин снова виден только на master.
      ["server/ops/relay/Dockerfile", { plugins: "true" }],
      ["skills/engineer-egui/SKILL.md", { scripts: "true", plugins: "true" }],
      ["skills/engineer-egui/assets/demo.png", { scripts: "true", plugins: "true" }],
    ]
    for (const [path, expectAreas] of cases) {
      const out = runOne(path, "changed\n", "pull_request")
      for (const [area, value] of Object.entries(expectAreas)) {
        expect(out[area]).toBe(value)
      }
    }
  })

  test("pull_request: любой *.sh → plugins=true вторым кейсом поверх первого (#2651)", () => {
    // relay-deploy-contract обходит всё дерево *.sh на CR-байты.
    expect(runOne("server/ops/task-env.sh", "changed\n", "pull_request").plugins).toBe("true")
    const stand = runOne("server/ops/stand/e2e.sh", "changed\n", "pull_request")
    expect(stand.stand).toBe("true")
    expect(stand.plugins).toBe("true")
    // *.sh вне stand/ui/scripts-области даёт только plugins.
    const plain = runOne("server/ops/check-migration-numbers.sh", "changed\n", "pull_request")
    expect(plain.plugins).toBe("true")
    expect(plain.scripts).toBe("false")
    // Второй case не затеняет scripts/ui-области первого: wiki-backup и ui-скрипты
    // едут также в свои джобы (tester #2651).
    const backup = runOne("server/ops/wiki-backup/retention.test.sh", "changed\n", "pull_request")
    expect(backup.scripts).toBe("true")
    expect(backup.plugins).toBe("true")
    const uiSh = runOne("server/ui/snapshot-retry.test.sh", "changed\n", "pull_request")
    expect(uiSh.ui).toBe("true")
    expect(uiSh.plugins).toBe("true")
  })

  test("pull_request: удаление носителя lib-пина всё равно включает его область (tester #2651)", () => {
    // git diff --name-only несёт удалённый путь — снос AGENTS.md/agents/* обязан
    // триггерить те же rust+plugins, что и правка (иначе пин краснеет молча).
    const out = runDeleted("agents/developer.md")
    expect(out.rust).toBe("true")
    expect(out.plugins).toBe("true")
  })

  test("pull_request: design/sync.py и design/tests/** → только designsync (#2459)", () => {
    for (const path of ["design/sync.py", "design/tests/test_sync_collect_plan.py"]) {
      const out = runOne(path, "changed\n", "pull_request")
      expect(out.designsync).toBe("true")
      expect(out.rust).toBe("false")
      expect(out.ui).toBe("false")
    }
    expect(runOne("design/README.md", "changed\n", "pull_request").designsync).toBe("false")
  })

  test("pull_request: правка самого ci.yml → run_all", () => {
    const out = runOne(".github/workflows/ci.yml", "changed\n", "pull_request")
    expect(out).toEqual({ rust: "true", plugins: "true", stand: "true", scripts: "true", ui: "true", designsync: "true" })
  })

  test("push: run_all независимо от диффа", () => {
    const out = runOne("README.md", "changed\n", "push")
    expect(out).toEqual({ rust: "true", plugins: "true", stand: "true", scripts: "true", ui: "true", designsync: "true" })
  })
})

/** Один прогон удаления базового файла: свежая песочница, outputs шага. */
function runDeleted(path: string): Record<string, string> {
  let out: Record<string, string> = {}
  withSandbox((dir) => {
    rmSync(join(dir, path))
    const add = spawnSync("git", ["add", "-A"], { cwd: dir, stdio: "pipe" })
    if (add.status !== 0) throw new Error(`git add: ${add.stderr.toString()}`)
    const c = spawnSync("git", ["commit", "-m", `delete ${path}`], { cwd: dir, stdio: "pipe" })
    if (c.status !== 0) throw new Error(`git commit: ${c.stderr.toString()}`)
    out = runStep(dir, "pull_request")
  })
  return out
}

/** Один прогон: свежая песочница, одна правка, outputs шага. */
function runOne(path: string, content: string, eventName: string): Record<string, string> {
  let out: Record<string, string> = {}
  withSandbox((dir) => {
    commit(dir, path, content)
    out = runStep(dir, eventName)
  })
  return out
}

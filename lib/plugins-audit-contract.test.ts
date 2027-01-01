// lib/plugins-audit-contract.test.ts — пин контракта зависимостей plugins/
// (uwuwu#1610, #1856): адвизории в транзитивном дереве устранены корневыми
// overrides в plugins/package.json + пересобранным bun.lock.
// Статическая часть читает файлы локально, сети нет (как
// ci-contract.test.ts); живой `bun audit` — под гвардом UWUWU_E2E=1
// (культура репо: qlty-review.test.ts, screen-review.test.ts).
//
// Пинится поведение, а не точные версии: ни одна резолюция перечисленных
// пакетов не должна вернуться в уязвимый диапазон. Снятие override или регенерация
// lockfile со старыми копиями ломает тест; безобидный ап патченной версии —
// нет (конкретную версию не закрепляем — она со временем устареет).
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const PLUGINS = join(import.meta.dir, "..", "plugins")

type Pkg = { overrides: Record<string, string> }
type Lock = { overrides: Record<string, string>; packages: Record<string, unknown> }

/** bun.lock — JSONC (trailing comma): снимаем разделители, не трогая строки. */
function readJsonc<T>(path: string): T {
  return JSON.parse(readFileSync(path, "utf8").replace(/,(\s*[}\]])/g, "$1")) as T
}

const pkg = readJsonc<Pkg>(join(PLUGINS, "package.json"))
const lock = readJsonc<Lock>(join(PLUGINS, "bun.lock"))

type Fix = { name: string; min: number[]; advisory: string; override: boolean; allowZero?: boolean }
const FIXES: Fix[] = [
  // allowZero: f3d4b09c убрал все копии @opentelemetry/* из резолюции bun.lock,
  // override в package.json/lockfile остался — пакет отсутствует легитимно,
  // свойство «нет уязвимой копии» для пустого множества истинно вакуумно.
  { name: "@opentelemetry/core", min: [2, 8, 0], advisory: "GHSA-8988-4f7v-96qf", override: true, allowZero: true },
  // glob: пол 14.0.9 закрывает GHSA-c2rc (<14.0.9) и GHSA-hp5p; остаток
  // GHSA-ph72 (<=15.0.4) и GHSA-w4g8 (<15.0.14) чинится только glob 15.x —
  // мажорный фикс, строка uwuwu#3065.
  { name: "glob", min: [14, 0, 9], advisory: "GHSA-c2rc-mfgr-7g6v", override: true },
  { name: "minimatch", min: [11, 0, 25], advisory: "GHSA-p9q2-3w37-w9wr", override: true },
  { name: "cross-spawn", min: [7, 1, 2], advisory: "GHSA-ghv9-86vm-4v8m", override: true },
  { name: "tar", min: [8, 2, 1], advisory: "GHSA-q375-c72j-q2hj", override: true },
  { name: "ws", min: [8, 23, 4], advisory: "GHSA-8862-65x6-997w", override: true },
  { name: "postcss-selector-parser", min: [7, 1, 8], advisory: "GHSA-67xj-gfww-g738", override: true },
]

function atLeast(version: string, min: number[]): boolean {
  const m = /^(\d+)\.(\d+)\.(\d+)/.exec(version)
  if (!m) return false
  const got = [Number(m[1]), Number(m[2]), Number(m[3])]
  for (let i = 0; i < 3; i++) {
    if (got[i] !== min[i]) return got[i] > min[i]
  }
  return true
}

/** Все версии пакета, реально присутствующие в резолюции lockfile. */
function resolved(name: string): string[] {
  const out = new Set<string>()
  for (const entry of Object.values(lock.packages)) {
    const spec = Array.isArray(entry) ? (entry as unknown[])[0] : undefined
    if (typeof spec !== "string") continue
    const m = /^(.+)@(\d+\.\d+\.\d+.*)$/.exec(spec)
    if (m && m[1] === name) out.add(m[2])
  }
  return [...out].sort()
}

describe("plugins/ — резолюции транзитивных зависимостей (uwuwu#1610, #1856)", () => {
  for (const fix of FIXES) {
    if (fix.override) {
      test(`${fix.name}: override жив и в package.json, и в lockfile`, () => {
        expect(pkg.overrides).toHaveProperty(fix.name)
        expect(lock.overrides[fix.name]).toBe(pkg.overrides[fix.name])
      })
    }

    test(`${fix.name}: все копии в lockfile патченые (${fix.advisory})`, () => {
      const versions = resolved(fix.name)
      // Пустое множество проходит вакуумно только у allowZero-пакета;
      // для остальных отсутствие копии = битый парсер/лок — красный.
      if (!fix.allowZero) expect(versions.length).toBeGreaterThan(0)
      for (const v of versions) {
        expect(atLeast(v, fix.min), `${fix.name}@${v} — уязвимая копия в резолюции (${fix.advisory})`).toBe(true)
      }
    })
  }
})

describe("allowZero — только у @opentelemetry/core (#2229)", () => {
  test("пустое множество разрешено ровно одному пакету", () => {
    const allowed = FIXES.filter((f) => f.allowZero).map((f) => f.name)
    expect(allowed).toEqual(["@opentelemetry/core"])
  })

  test("уязвимая копия ниже минимума не проходит atLeast", () => {
    const core = FIXES.find((f) => f.name === "@opentelemetry/core")
    if (!core) throw new Error("@opentelemetry/core отсутствует в FIXES")
    expect(atLeast("2.7.0", core.min)).toBe(false)
    expect(atLeast("2.8.0", core.min)).toBe(true)
  })
})

const auditE2E = process.env.UWUWU_E2E === "1"

describe("bun audit plugins/ — живой прогон (UWUWU_E2E=1)", () => {
  test.skipIf(!auditE2E)(
    "изолированная копия package.json + bun.lock → 0 уязвимостей",
    async () => {
      const { execFileSync } = await import("node:child_process")
      const { copyFileSync, mkdtempSync, rmSync } = await import("node:fs")
      const { tmpdir } = await import("node:os")

      // Фикстура из двух файлов дельты: аудит читает lockfile, node_modules не нужен.
      const dir = mkdtempSync(join(tmpdir(), "plugins-audit-e2e-"))
      try {
        for (const f of ["package.json", "bun.lock"]) copyFileSync(join(PLUGINS, f), join(dir, f))
        const out = execFileSync("bun", ["audit"], {
          cwd: dir,
          encoding: "utf8",
          stdio: ["ignore", "pipe", "pipe"],
          timeout: 120_000,
        })
        expect(out).toContain("No vulnerabilities found")
        expect(out).not.toContain("vulnerabilities (")
      } finally {
        rmSync(dir, { recursive: true, force: true })
      }
    },
    120_000,
  )
})

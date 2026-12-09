// qlty-review.test.ts — юнит-тесты ядра машинного ревьюера (bun test, без
// реального git/qlty: SARIF-фикстуры из живого прогона qlty 0.661.0,
// git/qlty подменяются ReviewDeps). Контракт SARIF — константа
// SARIF_CONTRACT_FIELDS; нехватка поля = громкая ошибка, не пустой отчёт
// (исключение — region.startLine: по SARIF-спеке опционален, толерантный
// рендер «строка неизвестна», инцидент demo-project 20261108203611).
import { describe, expect, test } from "bun:test"
import {
  applyFilters,
  hiddenNotes,
  parseSarif,
  renderReport,
  SARIF_CONTRACT_FIELDS,
  type QltyFinding,
} from "./qlty-review-core"
import { runReview, type ReviewDeps } from "./qlty-review"

// Живой SARIF qlty 0.661.0 (qlty check --sarif на py-файле с ruff/radarlint
// находками), структурно сокращён до контрактных полей.
const SARIF_OK = JSON.stringify({
  runs: [
    {
      tool: { driver: { semanticVersion: "0.661.0" } },
      results: [
        {
          ruleId: "ruff:F401",
          level: "warning",
          message: { text: "`os` imported but unused" },
          locations: [{ physicalLocation: { artifactLocation: { uri: "src/a.py" }, region: { startLine: 1 } } }],
        },
        {
          ruleId: "ruff:F841",
          level: "warning",
          message: { text: "Local variable `y` is assigned to but never used" },
          locations: [{ physicalLocation: { artifactLocation: { uri: "src/a.py" }, region: { startLine: 5 } } }],
        },
        {
          ruleId: "radarlint-python:python:S1481",
          level: "note",
          message: { text: 'Remove the unused local variable "y".' },
          locations: [{ physicalLocation: { artifactLocation: { uri: "src/a.py" }, region: { startLine: 5 } } }],
        },
      ],
    },
  ],
})

const f = (over: Partial<QltyFinding>): QltyFinding => ({
  ruleId: "ruff:F401",
  level: "warning",
  path: "src/a.py",
  line: 1,
  message: "`os` imported but unused",
  ...over,
})

describe("parseSarif — startLine толерантен (инцидент demo-project 20261108203611)", () => {
  // Регресс инцидента: qlty-плагин отдал находку без region.startLine —
  // рендер отдаёт отчёт с «строка неизвестна», вызов не падает.
  test("нет region.startLine → line: null, не throw", () => {
    const sarif = JSON.stringify({
      runs: [
        {
          tool: { driver: { semanticVersion: "0.661.0" } },
          results: [{ ruleId: "x:1", level: "warning", message: { text: "m" }, locations: [{ physicalLocation: { artifactLocation: { uri: "a.py" } } }] }],
        },
      ],
    })
    const { findings } = parseSarif(sarif, "test")
    expect(findings).toHaveLength(1)
    expect(findings[0].line).toBeNull()
    expect(findings[0].path).toBe("a.py")
  })

  test("region отсутствует целиком → line: null (whole-file находка по SARIF-спеке)", () => {
    const sarif = JSON.stringify({
      runs: [
        {
          tool: { driver: { semanticVersion: "0.661.0" } },
          results: [{ ruleId: "osv-scanner:GO-2026-1234", level: "error", message: { text: "vuln" }, locations: [{ physicalLocation: { artifactLocation: { uri: "go.mod" } } }] }],
        },
      ],
    })
    const { findings } = parseSarif(sarif, "test")
    expect(findings[0].line).toBeNull()
  })

  test("startLine не число (дрейф типа) → line: null, не throw", () => {
    const sarif = JSON.stringify({
      runs: [
        {
          tool: { driver: { semanticVersion: "0.661.0" } },
          results: [{ ruleId: "x:1", level: "warning", message: { text: "m" }, locations: [{ physicalLocation: { artifactLocation: { uri: "a.py" }, region: { startLine: "5" } } }] }],
        },
      ],
    })
    expect(parseSarif(sarif, "test").findings[0].line).toBeNull()
  })

  test("рендер null-строки — «строка неизвестна», findings с line — как раньше", () => {
    const md = renderReport({
      qltyVersion: "0.661.0",
      scope: "diff",
      upstream: "origin/master",
      directory: "/repo",
      notes: [],
      delta: [f({ line: null, path: "go.mod", ruleId: "osv-scanner:GO-2026-1234", level: "error", message: "vuln" }), f({ line: 3 })],
      smells: [],
    })
    expect(md).toContain("- [osv-scanner:GO-2026-1234] go.mod (line unknown) (error) — vuln")
    expect(md).toContain("- [ruff:F401] src/a.py:3 (warning) — `os` imported but unused")
    expect(md).toContain("Verdict: 2 delta + 0 smells.")
  })

  test("startLine не в контракте обязательных полей", () => {
    expect(SARIF_CONTRACT_FIELDS.some((x) => x.includes("startLine"))).toBe(false)
  })

  test("applyFilters не падает на null-строке (level и paths) — whole-file находки проходят фильтры как все", () => {
    const wholeFile = f({ line: null, path: "go.mod", level: "error", ruleId: "osv-scanner:GO-2026-1234", message: "vuln" })
    // дефолт low: error проходит
    expect(applyFilters([wholeFile, f({ line: 3 })], {})).toHaveLength(2)
    // level=medium/high: error (и null-строка) не отсекается
    expect(applyFilters([wholeFile], { level: "medium" })).toHaveLength(1)
    expect(applyFilters([wholeFile], { level: "high" })).toHaveLength(1)
    // paths-глоб применяется к пути без строки
    expect(applyFilters([wholeFile], { paths: ["go.mod"] })).toHaveLength(1)
    expect(applyFilters([wholeFile], { paths: ["src/*"] })).toHaveLength(0)
    // paths+level вместе
    expect(applyFilters([wholeFile], { paths: ["go.mod"], level: "medium" })).toHaveLength(1)
  })
})

describe("parseSarif — контракт SARIF", () => {
  test("валидный SARIF → находки + версия qlty", () => {
    const { findings, qltyVersion } = parseSarif(SARIF_OK, "test")
    expect(qltyVersion).toBe("0.661.0")
    expect(findings).toHaveLength(3)
    expect(findings[0]).toEqual({
      ruleId: "ruff:F401",
      level: "warning",
      path: "src/a.py",
      line: 1,
      message: "`os` imported but unused",
    })
  })

  test("не JSON → громкая ошибка", () => {
    expect(() => parseSarif("not json at all", "test")).toThrow(/is not SARIF/)
  })

  test("пустой runs → контракт нарушен", () => {
    expect(() => parseSarif(JSON.stringify({ runs: [] }), "test")).toThrow(/the SARIF contract is broken.*runs\[0\]/)
  })

  test.each([
    ["нет semanticVersion", { runs: [{ tool: { driver: {} }, results: [] }] }],
    [
      "нет ruleId у result",
      {
        runs: [
          {
            tool: { driver: { semanticVersion: "0.661.0" } },
            results: [{ level: "warning", message: { text: "m" }, locations: [{ physicalLocation: { artifactLocation: { uri: "a.py" }, region: { startLine: 1 } } }] }],
          },
        ],
      },
    ],
    [
      "нет uri у result",
      {
        runs: [
          {
            tool: { driver: { semanticVersion: "0.661.0" } },
            results: [{ ruleId: "x:1", level: "warning", message: { text: "m" }, locations: [{ physicalLocation: { region: { startLine: 1 } } }] }],
          },
        ],
      },
    ],
  ])("дрейф формата (%s) → громкая ошибка с версией контракта", (_name, broken) => {
    expect(() => parseSarif(JSON.stringify(broken), "test")).toThrow(/the SARIF contract is broken/)
    try {
      parseSarif(JSON.stringify(broken), "test")
    } catch (e) {
      expect((e as Error).message).toContain(SARIF_CONTRACT_FIELDS[0])
    }
  })
})

describe("applyFilters — paths и level", () => {
  const findings = [
    f({ path: "cli/src/a.ts", line: 1, level: "warning" }),
    f({ path: "cli/src/deep/b.ts", line: 2, level: "note" }),
    f({ path: "docs/readme.md", line: 3, level: "warning", ruleId: "shellcheck:SC2034", message: "variable appears unused" }),
    f({ path: "factory/lib.ts", line: 4, level: "error" }),
  ]

  test("level=note — показывать всё", () => {
    expect(applyFilters(findings, { level: "note" })).toHaveLength(4)
  })

  test("дефолт low отсекает только SARIF-note (warning/error проходят)", () => {
    const kept = applyFilters(findings, {})
    expect(kept).toHaveLength(3)
    expect(kept.some((x) => x.level === "note")).toBe(false)
  })

  // Регресс origa#1082 / uwuwu#2186: форматтер отдаёт whole-file находку
  // уровнем note; дефолтный порог low её режет, CI по ней красный. Вердикт
  // обязан оговорить скрытое, а не выдавать «0 delta» как чистый.
  test("дефолтный порог не выдаёт вердикт без оговорки о скрытых note-находках", () => {
    const fmtNote = f({
      path: "tts/x.py",
      line: null,
      level: "note",
      ruleId: "ruff:fmt",
      message: "Incorrect formatting, autoformat by running qlty fmt.",
    })
    // Сегодняшнее поведение: отсекается порогом low.
    expect(applyFilters([fmtNote], { level: "low" })).toHaveLength(0)
    // Оговорка несёт число скрытых находок и число форматтерных среди них.
    const hidden = hiddenNotes([fmtNote], { level: "low" })
    expect(hidden).toEqual({ total: 1, fmt: 1 })
    const base = {
      qltyVersion: "0.661.0",
      scope: "diff" as const,
      upstream: "origin/master",
      directory: "/repo",
      notes: [],
    }
    const clean = renderReport({ ...base, delta: [], smells: [], hidden })
    expect(clean).not.toContain("✅ no new machine findings.")
    expect(clean).not.toMatch(/Verdict: 0 delta \+ 0 smells\.$/m)
    expect(clean).toContain("hidden note: 1")
    expect(clean).toContain("fmt: 1")
    const withSmell = renderReport({
      ...base,
      delta: [],
      smells: [f({ ruleId: "qlty:similar-code", message: "similar code", level: "warning" })],
      hidden,
    })
    expect(withSmell).not.toMatch(/Verdict: 0 delta \+ 1 smells\.$/m)
    expect(withSmell).toContain("hidden note: 1 (fmt: 1)")
  })

  test("уровень note оговорку не добавляет: находки видимы, вердикт прежний", () => {
    const fmtNote = f({ path: "tts/x.py", line: null, level: "note", ruleId: "ruff:fmt" })
    expect(applyFilters([fmtNote], { level: "note" })).toHaveLength(1)
    expect(hiddenNotes([fmtNote], { level: "note" })).toEqual({ total: 0, fmt: 0 })
    const md = renderReport({
      qltyVersion: "0.661.0",
      scope: "diff",
      upstream: "origin/master",
      directory: "/repo",
      notes: [],
      delta: [fmtNote],
      smells: [],
      hidden: hiddenNotes([fmtNote], { level: "note" }),
    })
    expect(md).toContain("Verdict: 1 delta + 0 smells.")
    expect(md).not.toContain("hidden note")
  })

  test("paths-глоб: * не пересекает /, ** пересекает", () => {
    expect(applyFilters(findings, { paths: ["cli/src/*.ts"] })).toHaveLength(1)
    expect(applyFilters(findings, { paths: ["cli/**/*.ts"], level: "note" })).toHaveLength(2)
    expect(applyFilters(findings, { paths: ["docs/*", "factory/*"] })).toHaveLength(2)
  })

  test("level=note + paths вместе", () => {
    expect(applyFilters(findings, { paths: ["cli/**"], level: "note" })).toHaveLength(2)
  })

  test("SARIF-error не отсекается никогда (medium/high)", () => {
    const withError = [
      f({ path: "cli/src/a.ts", level: "warning" }),
      f({ path: "cli/src/a.ts", line: 7, level: "error", ruleId: "osv-scanner:GO-2026-1234" }),
    ]
    expect(applyFilters(withError, { level: "medium" })).toHaveLength(1)
    expect(applyFilters(withError, { level: "medium" })[0].level).toBe("error")
    expect(applyFilters(withError, { level: "high" })).toHaveLength(1)
    expect(applyFilters(withError, { level: "high" })[0].level).toBe("error")
    expect(applyFilters(withError, { level: "low" })).toHaveLength(2)
  })
})

describe("renderReport — формат по мотивам qltysh", () => {
  test("группы, атрибуция [plugin:rule], итог", () => {
    const md = renderReport({
      qltyVersion: "0.661.0",
      scope: "diff",
      upstream: "origin/master",
      directory: "/repo",
      notes: [],
      delta: [f({ ruleId: "ruff:F401", path: "src/new.py", line: 3 })],
      smells: [f({ ruleId: "qlty:similar-code", path: "src/x.py", line: 10, level: "warning", message: "Found 16 lines of similar code in 2 locations (mass = 53)" })],
    })
    expect(md).toContain("**Машинный ревью (qlty v0.661.0)** — scope `diff`")
    expect(md).toContain("**Delta (qlty check --upstream: findings in changed lines)**")
    expect(md).toContain("- [ruff:F401] src/new.py:3 (warning) — `os` imported but unused")
    expect(md).toContain("**Smells (qlty smells, new against upstream)**")
    expect(md).toContain("- [qlty:similar-code] src/x.py:10")
    expect(md).toContain("Verdict: 1 delta + 1 smells.")
  })

  test("чистый прогон — без групп, ✅-итог", () => {
    const md = renderReport({
      qltyVersion: "0.661.0",
      scope: "diff",
      upstream: "origin/master",
      directory: "/repo",
      notes: [],
      delta: [],
      smells: [],
    })
    expect(md).toContain("✅ no new machine findings.")
    expect(md).not.toContain("**Delta (")
    expect(md).not.toContain("**Smells (")
  })

  test("notes идут предупреждениями в шапку", () => {
    const md = renderReport({
      qltyVersion: "0.661.0",
      scope: "commit",
      upstream: "origin/master",
      directory: "/repo",
      commit: "abc123",
      notes: ["scope=commit: a run over the working copy."],
      delta: [],
      smells: [],
    })
    expect(md).toContain("scope `commit` (`abc123`)")
    expect(md).toContain("> ⚠ scope=commit: a run over the working copy.")
  })
})

// ——— runReview с fake-deps (без реального git/qlty) ———

interface FakeRepo {
  /** вывод git-команд по первому аргументу */
  git: Record<string, string>
  /** ответ qlty по аргументам; throw в fake —qlty не должен был вызываться */
  qlty: (args: string[]) => string
}

function fakeDeps(repo: FakeRepo): ReviewDeps {
  return {
    git: async (args: string[], _cwd: string) => {
      const key = args.join(" ")
      if (!(key in repo.git)) throw new Error(`fake git: нет сценария для «${key}»`)
      return repo.git[key]
    },
    qlty: async (args: string[]) => repo.qlty(args),
  }
}

const DELTA_SARIF = JSON.stringify({
  runs: [
    {
      tool: { driver: { semanticVersion: "0.661.0" } },
      results: [
        {
          ruleId: "ruff:F401",
          level: "warning",
          message: { text: "`os` imported but unused" },
          locations: [{ physicalLocation: { artifactLocation: { uri: "src/changed.py" }, region: { startLine: 1 } } }],
        },
        {
          ruleId: "clippy:needless_return",
          level: "warning",
          message: { text: "unneeded `return` statement" },
          locations: [{ physicalLocation: { artifactLocation: { uri: "src/changed.py" }, region: { startLine: 9 } } }],
        },
      ],
    },
  ],
})

const SMELLS_EMPTY = JSON.stringify({ runs: [{ tool: { driver: { semanticVersion: "0.661.0" } }, results: [] }] })

// qlty в --sarif-режиме на пустой дельте отдаёт SARIF с пустыми results
// (живая проба 08.11) — текст «No modified files» только без --sarif.
const EMPTY_RESULTS_SARIF = JSON.stringify({
  runs: [{ tool: { driver: { semanticVersion: "0.661.0" } }, results: [] }],
})

const isSmellsCall = (args: string[]) => args[0] === "smells"

describe("runReview — оркестрация на fake-deps", () => {
  test("diff: строковая дельта против merge-base через qlty --upstream", async () => {
    let upstreamArg: string | undefined
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "abcbase123" },
      qlty: (args) => {
        if (isSmellsCall(args)) {
          upstreamArg = args[args.indexOf("--upstream") + 1]
          return SMELLS_EMPTY
        }
        expect(args).toContain("--upstream")
        expect(args).toContain("abcbase123")
        return DELTA_SARIF
      },
    }
    const r = await runReview({ scope: "diff", directory: "/repo", upstream: "origin/master" }, fakeDeps(repo))
    expect(r.delta).toBe(2)
    expect(r.smells).toBe(0)
    expect(r.qltyVersion).toBe("0.661.0")
    expect(r.markdown).toContain("[ruff:F401] src/changed.py:1")
    expect(r.markdown).toContain("Delta (qlty check --upstream")
    // smells — против той же базы merge-base
    expect(upstreamArg).toBe("abcbase123")
  })

  test("commit: база — родитель коммита (rev-parse ^), note в отчёте", async () => {
    const repo: FakeRepo = {
      git: { "rev-parse feedbac4^": "abcbase123" },
      qlty: (args) => {
        if (isSmellsCall(args)) return SMELLS_EMPTY
        expect(args).toContain("abcbase123")
        return DELTA_SARIF
      },
    }
    const r = await runReview({ scope: "commit", directory: "/repo", commit: "feedbac4" }, fakeDeps(repo))
    expect(r.markdown).toContain("scope `commit` (`feedbac4`)")
    expect(r.markdown).toContain("> ⚠ scope=commit: a run over the working copy")
    expect(r.delta).toBe(2)
  })

  test("commit без родителя (корневой) — громкая ошибка", async () => {
    const repo: FakeRepo = {
      git: { "rev-parse rootcafe^": "" },
      qlty: () => {
        throw new Error("qlty не должен вызываться без базы")
      },
    }
    expect(
      runReview({ scope: "commit", directory: "/repo", commit: "rootcafe" }, fakeDeps(repo)),
    ).rejects.toThrow(/has no parent/)
  })

  test("пустая дельта (SARIF с пустыми results) — ✅-отчёт", async () => {
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "abcbase123" },
      qlty: (args) => (isSmellsCall(args) ? SMELLS_EMPTY : EMPTY_RESULTS_SARIF),
    }
    const r = await runReview({ scope: "diff", directory: "/repo" }, fakeDeps(repo))
    expect(r.markdown).toContain("✅ no new machine findings.")
    expect(r.qltyVersion).toBe("0.661.0")
    expect(r.delta).toBe(0)
    expect(r.smells).toBe(0)
  })

  test("дефолтный порог: whole-file ruff:fmt уровнем note — вердикт с оговоркой", async () => {
    const fmtSarif = JSON.stringify({
      runs: [
        {
          tool: { driver: { semanticVersion: "0.661.0" } },
          results: [
            {
              ruleId: "ruff:fmt",
              level: "note",
              message: { text: "Incorrect formatting, autoformat by running qlty fmt." },
              locations: [{ physicalLocation: { artifactLocation: { uri: "tts/x.py" } } }],
            },
          ],
        },
      ],
    })
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "abcbase123" },
      qlty: (args) => (isSmellsCall(args) ? SMELLS_EMPTY : fmtSarif),
    }
    const r = await runReview({ scope: "diff", directory: "/repo" }, fakeDeps(repo))
    expect(r.delta).toBe(0)
    expect(r.smells).toBe(0)
    expect(r.markdown).not.toContain("✅ no new machine findings.")
    expect(r.markdown).toContain("Verdict: 0 delta + 0 smells — hidden note: 1 (fmt: 1).")
  })

  test("paths-фильтр режет дельту отчёта (считаются отфильтрованные)", async () => {
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "abcbase123" },
      qlty: (args) => (isSmellsCall(args) ? SMELLS_EMPTY : DELTA_SARIF),
    }
    const r = await runReview({ scope: "diff", directory: "/repo", paths: ["src/changed.py"] }, fakeDeps(repo))
    expect(r.delta).toBe(2)
    const filtered = await runReview({ scope: "diff", directory: "/repo", paths: ["docs/*"] }, fakeDeps(repo))
    expect(filtered.delta).toBe(0)
    expect(filtered.markdown).toContain("✅ no new machine findings.")
  })

  test("смешанная дельта (есть line и без startLine) — отчёт, не ошибка (инцидент 10.11)", async () => {
    const mixedSarif = JSON.stringify({
      runs: [
        {
          tool: { driver: { semanticVersion: "0.661.0" } },
          results: [
            {
              ruleId: "ruff:F401",
              level: "warning",
              message: { text: "`os` imported but unused" },
              locations: [{ physicalLocation: { artifactLocation: { uri: "src/changed.py" }, region: { startLine: 1 } } }],
            },
            {
              ruleId: "osv-scanner:GO-2026-1234",
              level: "error",
              message: { text: "vuln in dependency" },
              locations: [{ physicalLocation: { artifactLocation: { uri: "go.mod" } } }],
            },
          ],
        },
      ],
    })
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "abcbase123" },
      qlty: (args) => (isSmellsCall(args) ? SMELLS_EMPTY : mixedSarif),
    }
    const r = await runReview({ scope: "diff", directory: "/repo" }, fakeDeps(repo))
    expect(r.delta).toBe(2)
    expect(r.markdown).toContain("[ruff:F401] src/changed.py:1")
    expect(r.markdown).toContain("[osv-scanner:GO-2026-1234] go.mod (line unknown)")
    expect(r.markdown).not.toContain("the SARIF contract is broken")
  })

  test("пустой merge-base — громкая ошибка", async () => {
    const repo: FakeRepo = {
      git: { "merge-base origin/master HEAD": "" },
      qlty: () => "",
    }
    expect(
      runReview({ scope: "diff", directory: "/repo" }, fakeDeps(repo)),
    ).rejects.toThrow(/merge-base.*is empty/)
  })
})

// ——— живой e2e: git+qlty подпроцессы, realDeps (гвард UWUWU_E2E=1) ———
// Главный пользовательский сценарий тула end-to-end: tmp-git-репо с
// untracked-нарушителем → живой `qlty check --upstream` → SARIF → parse →
// отчёт. Не инцидент-класс (живые плагины отдают region) — толерантность к
// безстрочным находкам закреплена юнитами выше и прогоном на живом
// osv-scanner SARIF (без region.startLine) из пробы demo-project 20261108203611.
// Гвард по культуре репо: без UWUWU_E2E=1 сразу зелёный (CI qlty ставит,
// но плагин-инсталл в свежем tmp-репо делает ран хрупким/медленным).

const qltyE2E = process.env.UWUWU_E2E === "1"

describe("runReview e2e — живой qlty (UWUWU_E2E=1)", () => {
  test.skipIf(!qltyE2E)(
    "diff: untracked ruff-нарушитель → отчёт с находкой, не ошибка",
    async () => {
      const { execFileSync } = await import("node:child_process")
      const { mkdtempSync, rmSync, writeFileSync, mkdirSync } = await import("node:fs")
      const { tmpdir } = await import("node:os")
      const { join } = await import("node:path")

      const root = mkdtempSync(join(tmpdir(), "qlty-review-e2e-"))
      const git = (args: string[], cwd = root) => execFileSync("git", args, { cwd, stdio: "pipe" }).toString()
      try {
        mkdirSync(join(root, ".qlty"), { recursive: true })
        writeFileSync(join(root, ".qlty", "qlty.toml"), 'config_version = "0"\n\n[[source]]\nname = "default"\ndefault = true\n\n[[plugin]]\nname = "ruff"\ndrivers = ["lint"]\n')
        writeFileSync(join(root, "README.md"), "# e2e\n")
        git(["init", "-b", "master"])
        git(["config", "user.email", "e2e@test"])
        git(["config", "user.name", "e2e"])
        git(["add", ".qlty/qlty.toml", "README.md"])
        git(["commit", "-m", "init"])
        git(["branch", "origin/master"])
        // untracked-нарушитель: входит в дельту (доки тула), qlty гоняет его
        writeFileSync(join(root, "bad.py"), "import os\nprint('x')\n")

        const r = await runReview({ scope: "diff", directory: root })

        expect(r.delta).toBeGreaterThanOrEqual(1)
        expect(r.markdown).toContain("bad.py")
        expect(r.markdown).toContain("ruff:")
        expect(r.markdown).toContain("Итог:")
        expect(r.markdown).not.toContain("the SARIF contract is broken")
      } finally {
        rmSync(root, { recursive: true, force: true })
      }
    },
    120_000,
  )
})

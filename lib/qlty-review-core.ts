// lib/qlty-review-core.ts — чистые функции ядра машинного ревьюера: SARIF-
// парсинг с контрактом полей (анти-дрейф), glob/level-фильтры, рендер
// markdown-отчёта. Дельта — нативная строковая дельта qlty против upstream
// (qlty отдаёт только находки в изменённых строках; механика — задача
// 20261108060615-hjw3uqp), поэтому классификация «introduced vs baseline»
// не нужна. Без git/qlty-сайд-эффектов — тестируется напрямую
// (qlty-review.test.ts), оркестрация — qlty-review.ts.

// ——— типы ———

export interface QltyFinding {
  /** "ruff:F401" — атрибуция plugin:rule как у qltysh */
  ruleId: string
  /** SARIF-уровень: note | warning | error (грубее qlty- severity) */
  level: string
  path: string
  /** null = строка неизвестна: SARIF допускает локацию без region/startLine
   * (whole-file находка) — рендерится «строка неизвестна», вызов не падает
   * (инцидент 10.11, demo-project 20261108203611). */
  line: number | null
  message: string
}

export type ReviewScope = "diff" | "commit"
export type ReviewLevel = "note" | "low" | "medium" | "high"

export interface ReviewInput {
  scope: ReviewScope
  /** репо для прогона (дефолт — каталог сессии агента, см. qlty-review-directory) */
  directory: string
  /** дефолт origin/master */
  upstream?: string
  /** SHA/реф для scope=commit */
  commit?: string
  /** глоб-фильтр путей (*, **, ?) */
  paths?: string[]
  /** порог: note — показывать всё; ниже — SARIF-note отсекается и считается
   * в оговорке вердикта (hidden note). Дефолт low */
  level?: ReviewLevel
}

// ——— SARIF-контракт (анти-дрейф): нехватка любого поля = громкая ошибка ———

// region.startLine намеренно вне контракта: SARIF-спека допускает локацию
// без региона/строки (whole-file находка), qlty-плагины такое отдают —
// контрактом делать обязательным неверно, рендер толерантен (line: null).
export const SARIF_CONTRACT_FIELDS = [
  "runs[0].tool.driver.semanticVersion",
  "runs[0].results[].ruleId",
  "runs[0].results[].level",
  "runs[0].results[].message.text",
  "runs[0].results[].locations[0].physicalLocation.artifactLocation.uri",
] as const

const contractFail = (label: string, what: string): Error =>
  new Error(
    `${label}: the SARIF contract is broken — ${what}. Expected fields: ${SARIF_CONTRACT_FIELDS.join(", ")}. Did qlty update and change its format?`,
  )

interface SarifDocShape {
  runs?: Array<{
    tool?: { driver?: { semanticVersion?: unknown } }
    results?: Array<{
      ruleId?: unknown
      level?: unknown
      message?: { text?: unknown }
      locations?: Array<{
        physicalLocation?: {
          artifactLocation?: { uri?: unknown }
          region?: { startLine?: unknown }
        }
      }>
    }>
  }>
}

export function parseSarif(raw: string, label: string): { findings: QltyFinding[]; qltyVersion: string } {
  let doc: SarifDocShape
  try {
    doc = JSON.parse(raw) as SarifDocShape
  } catch {
    throw new Error(`${label}: output is not SARIF/JSON (is qlty installed and working?)`)
  }
  const run = doc.runs?.[0]
  if (!run) throw contractFail(label, "no runs[0]")
  const version = run.tool?.driver?.semanticVersion
  if (typeof version !== "string" || version === "") throw contractFail(label, "no tool.driver.semanticVersion")
  const results = run.results ?? []
  if (!Array.isArray(results)) throw contractFail(label, "results is not an array")

  const findings: QltyFinding[] = []
  for (let i = 0; i < results.length; i++) {
    const r = results[i]
    const loc = r.locations?.[0]?.physicalLocation
    const ruleId = r.ruleId
    const level = r.level
    const message = r.message?.text
    const path = loc?.artifactLocation?.uri
    const line = loc?.region?.startLine
    if (typeof ruleId !== "string" || ruleId === "") throw contractFail(label, `results[${i}].ruleId`)
    if (typeof level !== "string" || level === "") throw contractFail(label, `results[${i}].level`)
    if (typeof message !== "string") throw contractFail(label, `results[${i}].message.text`)
    if (typeof path !== "string" || path === "") throw contractFail(label, `results[${i}].locations[0].physicalLocation.artifactLocation.uri`)
    // startLine опционален (см. SARIF_CONTRACT_FIELDS): нет/не число — строка неизвестна
    findings.push({ ruleId, level, path, line: typeof line === "number" && Number.isFinite(line) ? line : null, message })
  }
  return { findings, qltyVersion: version }
}

// ——— фильтры ———

// SARIF-уровни грубее qlty severity: error — верхний ранг (не отсекается
// никогда при пороге ≤ high), warning — низкий (проходит при low/note),
// note — отсекается любым порогом выше note.
const LEVEL_RANK: Record<string, number> = {
  note: 0,
  low: 1,
  medium: 2,
  high: 3,
  warning: 1,
  error: 3,
}

/** note-находки, отсечённые порогом — их молчаливое исчезновение даёт
 * ложный «чистый» вердикт, хотя CI по форматтеру красный (uwuwu#2186). */
export interface HiddenNoteStats {
  /** всего отсечённых note-находок в скоупе фильтров */
  total: number
  /** из них с ruleId вида `<plugin>:fmt` (форматтеры) */
  fmt: number
}

const levelThreshold = (level?: ReviewLevel): number =>
  level === "note" ? 0 : LEVEL_RANK[level ?? "low"] ?? 1

const inScope = (f: QltyFinding, globs: RegExp[]): boolean =>
  globs.length === 0 || globs.some((g) => g.test(f.path))

function globToRegExp(glob: string): RegExp {
  let re = ""
  for (let i = 0; i < glob.length; i++) {
    const c = glob[i]
    if (c === "*") {
      if (glob[i + 1] === "*") {
        re += ".*"
        i++
      } else {
        re += "[^/]*"
      }
    } else if (c === "?") {
      re += "[^/]"
    } else {
      re += c.replace(/[.+^${}()|[\]\\]/g, "\\$&")
    }
  }
  return new RegExp(`^${re}$`)
}

export function applyFilters(
  findings: QltyFinding[],
  opts: { paths?: string[]; level?: ReviewLevel },
): QltyFinding[] {
  const threshold = levelThreshold(opts.level)
  const globs = (opts.paths ?? []).map(globToRegExp)
  return findings.filter((f) => (LEVEL_RANK[f.level] ?? 1) >= threshold && inScope(f, globs))
}

/** Счёт отсечённых порогом note-находок (включая форматтеры). Счёт, не
 * allow-list семейств: новый линтер с уровнем note не останется невидимым.
 * При `level: "note"` порог 0 — отсечения нет и оговорка не нужна. */
export function hiddenNotes(
  findings: QltyFinding[],
  opts: { paths?: string[]; level?: ReviewLevel },
): HiddenNoteStats {
  const threshold = levelThreshold(opts.level)
  const globs = (opts.paths ?? []).map(globToRegExp)
  const cut = findings.filter(
    (f) => f.level === "note" && (LEVEL_RANK[f.level] ?? 1) < threshold && inScope(f, globs),
  )
  return { total: cut.length, fmt: cut.filter((f) => f.ruleId.endsWith(":fmt")).length }
}

// ——— рендер отчёта ———

const fmtFinding = (f: QltyFinding): string =>
  f.line === null
    ? `- [${f.ruleId}] ${f.path} (line unknown) (${f.level}) — ${f.message}`
    : `- [${f.ruleId}] ${f.path}:${f.line} (${f.level}) — ${f.message}`

const fmtGroup = (title: string, findings: QltyFinding[]): string => {
  if (findings.length === 0) return ""
  return `**${title}**\n\n${findings.map(fmtFinding).join("\n")}\n`
}

export function renderReport(parts: {
  qltyVersion: string
  scope: ReviewScope
  upstream: string
  directory: string
  commit?: string
  notes: string[]
  delta: QltyFinding[]
  smells: QltyFinding[]
  /** отсечённые порогом note-находки — без оговорки вердикт был бы ложным */
  hidden?: HiddenNoteStats
}): string {
  const head = `**Машинный ревью (qlty v${parts.qltyVersion})** — scope \`${parts.scope}\`${parts.commit ? ` (\`${parts.commit}\`)` : ""} · upstream \`${parts.upstream}\` · ${parts.directory}`
  const notes = parts.notes.length > 0 ? `\n${parts.notes.map((n) => `> ⚠ ${n}`).join("\n")}\n` : ""
  const body =
    fmtGroup("Delta (qlty check --upstream: findings in changed lines)", parts.delta) +
    fmtGroup("Smells (qlty smells, new against upstream)", parts.smells)
  const total = parts.delta.length + parts.smells.length
  const hiddenCount = parts.hidden?.total ?? 0
  const hiddenNote = hiddenCount > 0 ? ` — hidden note: ${hiddenCount} (fmt: ${parts.hidden?.fmt ?? 0})` : ""
  const verdict =
    hiddenCount > 0
      ? `Verdict: ${parts.delta.length} delta + ${parts.smells.length} smells${hiddenNote}.`
      : total === 0
        ? "Verdict: ✅ no new machine findings."
        : `Verdict: ${parts.delta.length} delta + ${parts.smells.length} smells.`
  return `${head}\n${notes}\n${body}\n${verdict}`
}

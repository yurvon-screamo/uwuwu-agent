// opencode-go bypass: все модели этого провайдера идут мимо форвардера,
// retry-хука и авто-продолжения (слово владельца 09.12.2026).
import { describe, expect, test } from "bun:test"
import plugin, {
  createBypassTracker,
  isBypassedProvider,
} from "./index.ts"
import { isolateLogs } from "./test-logs.ts"

type HookEvent = {
  sessionID: string
  agent: string
  model: { providerID: string; id: string }
  baseURL?: string
  headers: Record<string, string>
  error?: { status?: number; type: string }
  attempt?: number
  decision?: Record<string, unknown>
}

type SetupCtx = Parameters<typeof plugin.setup>[0]

const makeCtx = (
  hooks: Map<string, (event: HookEvent) => void>,
  events: unknown,
): SetupCtx =>
  ({
    rpc: {
      register: async () => ({ events: { emit: async () => {} } }),
    },
    session: {
      hook: async (name: string, handler: (event: HookEvent) => void) => {
        hooks.set(name, handler)
        return { dispose: async () => {} }
      },
    },
    event: events,
  }) as unknown as SetupCtx

describe("opencode-go bypass", () => {
  test("провайдер opencode-go обходится, остальные — нет", () => {
    expect(isBypassedProvider("opencode-go")).toBe(true)
    expect(isBypassedProvider("zai-coding-plan")).toBe(false)
    expect(isBypassedProvider("opencode")).toBe(false)
  })

  test("сессия opencode-go помечается и снимается при смене модели", () => {
    const lines: string[] = []
    const tracker = createBypassTracker((line) => lines.push(line))
    tracker.note("ses_one", "opencode-go")
    expect(tracker.has("ses_one")).toBe(true)
    tracker.note("ses_one", "zai-coding-plan")
    expect(tracker.has("ses_one")).toBe(false)
    expect(lines).toEqual(["bypass opencode-go session=ses_one"])
  })

  test("другие сессии не помечаются", () => {
    const lines: string[] = []
    const tracker = createBypassTracker((line) => lines.push(line))
    tracker.note("ses_two", "zai-coding-plan")
    expect(tracker.has("ses_two")).toBe(false)
    expect(lines).toEqual([])
  })

  test("первый заход в обход пишется один раз на сессию, а не на каждый event", () => {
    const lines: string[] = []
    const tracker = createBypassTracker((line) => lines.push(line))
    const model = "deepseek-v4.1-flash"
    expect(tracker.note("ses_first", "opencode-go", model)).toBe(true)
    expect(tracker.note("ses_first", "opencode-go", model)).toBe(false)
    expect(tracker.note("ses_first", "opencode-go", model)).toBe(false)
    expect(lines).toEqual([`bypass opencode-go/${model} session=ses_first`])
    expect(tracker.note("ses_second", "opencode-go", model)).toBe(true)
    expect(lines).toHaveLength(2)
  })

  test("обычный провайдер не пишет в журнал обхода", () => {
    const lines: string[] = []
    const tracker = createBypassTracker((line) => lines.push(line))
    expect(tracker.note("ses_normal", "zai-coding-plan")).toBe(false)
    expect(tracker.has("ses_normal")).toBe(false)
    expect(lines).toEqual([])
  })

  test("хуки не меняют запрос и решение retry и пишут одну строку на сессию", async () => {
    await isolateLogs(async (lines) => {
      const hooks = new Map<string, (event: HookEvent) => void>()
      const ctx = makeCtx(hooks, {
        subscribe: ({ signal }: { signal: AbortSignal }) =>
          (async function* () {
            if (!signal.aborted) yield { type: "test.noop" }
            while (!signal.aborted) await Bun.sleep(10)
          })(),
      })
      const cleanup = await plugin.setup(ctx)
      try {
        const model = { providerID: "opencode-go", id: "deepseek-v4.1-flash" }
        const request: HookEvent = {
          sessionID: "ses_bypass",
          agent: "developer",
          model,
          baseURL: "https://opencode.ai/inference/go/openai/v1",
          headers: {},
        }
        hooks.get("model.request")?.(request)
        expect(request.baseURL).toBe("https://opencode.ai/inference/go/openai/v1")
        expect(Object.keys(request.headers)).toHaveLength(0)

        const retry: HookEvent = {
          sessionID: "ses_bypass",
          agent: "developer",
          model,
          headers: {},
          error: { status: 500, type: "provider.transport" },
          attempt: 2,
          decision: {},
        }
        hooks.get("retry")?.(retry)
        expect(retry.decision).toEqual({})
        expect(lines.filter((line) => line.includes("ses_bypass"))).toEqual([
          `bypass opencode-go/${model.id} session=ses_bypass`,
        ])
      } finally {
        await cleanup?.()
      }
    })
  })

  test("поток событий обходной сессии не пишет в журнал", async () => {
    await isolateLogs(async (lines, bypass) => {
      bypass.note("ses_hot_bypass", "opencode-go")
      const before = lines.filter((line) => line.includes("ses_hot_bypass"))
      let markDone = (): void => {}
      const done = new Promise<void>((resolve) => { markDone = resolve })
      const hooks = new Map<string, (event: HookEvent) => void>()
      const ctx = makeCtx(hooks, {
        subscribe: ({ signal }: { signal: AbortSignal }) =>
          (async function* () {
            for (let attempt = 0; attempt < 3; attempt += 1) {
              yield {
                type: "session.execution.failed",
                data: {
                  sessionID: "ses_hot_bypass",
                  error: { type: "provider.transport" },
                },
              }
            }
            yield {
              type: "session.execution.failed",
              data: {
                sessionID: "ses_control",
                error: { type: "auth" },
              },
            }
            markDone()
            while (!signal.aborted) await Bun.sleep(10)
          })(),
      })
      const cleanup = await plugin.setup(ctx)
      try {
        await done
        // Проверяющий сигнал: поток действительно дошел до обработчика.
        expect(lines).toContain("auto-continue skip session=ses_control non-transient type=auth")
        expect(lines.filter((line) => line.includes("ses_hot_bypass"))).toEqual(before)
        await cleanup?.()
        // Детерминированный дренаж (#2223 Low): завершение подписки после
        // аборта обязано лечь в коллектор до restore sink в isolateLogs.
        for (let i = 0; i < 100 && !lines.includes("event-subscribe ended"); i += 1) {
          await Bun.sleep(20)
        }
        expect(lines).toContain("event-subscribe ended")
      } finally {
        await cleanup?.()
      }
    })
  })

  test("isolateLogs восстанавливает прежние sink и bypass-трекер при исключении и снимает свои без прежних (#2267-пин)", async () => {
    const LOG_SINK = Symbol.for("sticky-retry.log-sink")
    const BYPASS_GUARD = Symbol.for("sticky-retry.bypass")
    const globals = globalThis as { [key: symbol]: unknown }
    const sentinel = (_line: string): void => {}
    const sentinelBypass = { probe: "2267" }
    globals[LOG_SINK] = sentinel
    globals[BYPASS_GUARD] = sentinelBypass
    try {
      await expect(isolateLogs(async () => { throw new Error("probe-2267") })).rejects.toThrow("probe-2267")
      expect(globals[LOG_SINK]).toBe(sentinel)
      expect(globals[BYPASS_GUARD]).toBe(sentinelBypass)
    } finally {
      delete globals[LOG_SINK]
      delete globals[BYPASS_GUARD]
    }
    await isolateLogs(async () => {})
    expect(LOG_SINK in globals).toBe(false)
    expect(BYPASS_GUARD in globals).toBe(false)
  })
})

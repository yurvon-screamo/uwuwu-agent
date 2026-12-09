// opencode-go bypass: все модели этого провайдера идут мимо форвардера,
// retry-хука и авто-продолжения (слово владельца 09.12.2026).
import { describe, expect, test } from "bun:test"
import plugin, {
  createBypassTracker,
  isBypassedProvider,
} from "./index.ts"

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

describe("opencode-go bypass", () => {
  test("провайдер opencode-go обходится, остальные — нет", () => {
    expect(isBypassedProvider("opencode-go")).toBe(true)
    expect(isBypassedProvider("zai-coding-plan")).toBe(false)
    expect(isBypassedProvider("opencode")).toBe(false)
  })

  test("сессия opencode-go помечается и снимается при смене модели", () => {
    const tracker = createBypassTracker()
    tracker.note("ses_one", "opencode-go")
    expect(tracker.has("ses_one")).toBe(true)
    tracker.note("ses_one", "zai-coding-plan")
    expect(tracker.has("ses_one")).toBe(false)
  })

  test("другие сессии не помечаются", () => {
    const tracker = createBypassTracker()
    tracker.note("ses_two", "zai-coding-plan")
    expect(tracker.has("ses_two")).toBe(false)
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

  test("хуки не меняют запрос и решение retry у opencode-go", async () => {
    const hooks = new Map<string, (event: HookEvent) => void>()
    const ctx = {
      rpc: {
        register: async () => ({ events: { emit: async () => {} } }),
      },
      session: {
        hook: async (name: string, handler: (event: HookEvent) => void) => {
          hooks.set(name, handler)
          return { dispose: async () => {} }
        },
      },
      event: {
        subscribe: ({ signal }: { signal: AbortSignal }) =>
          (async function* () {
            if (!signal.aborted) yield { type: "test.noop" }
            while (!signal.aborted) await Bun.sleep(10)
          })(),
      },
    } as unknown as Parameters<typeof plugin.setup>[0]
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
        error: { status: 500, type: "provider.transport" },
        attempt: 2,
        decision: {},
      }
      hooks.get("retry")?.(retry)
      expect(retry.decision).toEqual({})
    } finally {
      await cleanup?.()
    }
  })
})

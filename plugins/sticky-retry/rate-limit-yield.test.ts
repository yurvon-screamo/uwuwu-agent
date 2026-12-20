// 429 yield (#2786): хук retry не ретраит лимит провайдера — терминальный
// отказ хода уходит в журнал сессии, фолбэк-моделью владеет uwuwu-сервер.
// 5xx/transport хук по-прежнему форсирует ретрай по расписанию.
import { describe, expect, test } from "bun:test"
import plugin from "./index.ts"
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

describe("rate-limit yield (#2786)", () => {
  test("хук retry на 429 останавливает ретрай и пишет rate-limit-yield", async () => {
    await isolateLogs(async lines => {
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
        const model = { providerID: "zai-coding-plan", id: "glm-5.4" }
        const limited: HookEvent = {
          sessionID: "ses_rl",
          agent: "code-quality-reviewer",
          model,
          headers: {},
          error: { status: 429, type: "provider.rate-limit" },
          attempt: 1,
          decision: {},
        }
        hooks.get("retry")?.(limited)
        expect(limited.decision).toEqual({ retry: false })
        expect(lines.some(line => line.includes("rate-limit-yield session=ses_rl"))).toBe(true)

        const overloaded: HookEvent = {
          sessionID: "ses_rl",
          agent: "code-quality-reviewer",
          model,
          headers: {},
          error: { status: 503, type: "provider.api" },
          attempt: 1,
          decision: {},
        }
        hooks.get("retry")?.(overloaded)
        expect(overloaded.decision).toEqual({ retry: true, delay: 60_000 })
      } finally {
        await cleanup?.()
      }
    })
  })

  test("хук retry на rate-limit без status останавливает ретрай (#2816)", async () => {
    await isolateLogs(async lines => {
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
        const model = { providerID: "zai-coding-plan", id: "glm-5.4" }
        const limitedNoStatus: HookEvent = {
          sessionID: "ses_rl_nostatus",
          agent: "code-quality-reviewer",
          model,
          headers: {},
          error: { type: "provider.rate-limit" },
          attempt: 1,
          decision: {},
        }
        hooks.get("retry")?.(limitedNoStatus)
        expect(limitedNoStatus.decision).toEqual({ retry: false })
        expect(
          lines.some(line =>
            line.includes(
              "rate-limit-yield session=ses_rl_nostatus type=provider.rate-limit attempt=1",
            ),
          ),
        ).toBe(true)

        const transportNoStatus: HookEvent = {
          sessionID: "ses_rl_nostatus",
          agent: "code-quality-reviewer",
          model,
          headers: {},
          error: { type: "provider.transport" },
          attempt: 1,
          decision: {},
        }
        hooks.get("retry")?.(transportNoStatus)
        expect(transportNoStatus.decision).toEqual({ retry: true, delay: 60_000 })
      } finally {
        await cleanup?.()
      }
    })
  })

  test("auto-continue не репромптит rate-limit сессию", async () => {
    await isolateLogs(async lines => {
      const hooks = new Map<string, (event: HookEvent) => void>()
      let markDone = (): void => {}
      const done = new Promise<void>(resolve => {
        markDone = resolve
      })
      const ctx = makeCtx(hooks, {
        subscribe: ({ signal }: { signal: AbortSignal }) =>
          (async function* () {
            yield {
              type: "session.execution.failed",
              data: {
                sessionID: "ses_rl_event",
                error: { type: "provider.rate-limit", status: 429 },
              },
            }
            yield { type: "test.done" }
            markDone()
            while (!signal.aborted) await Bun.sleep(10)
          })(),
      })
      const cleanup = await plugin.setup(ctx)
      try {
        await done
        for (let i = 0; i < 100 && !lines.some(l => l.includes("auto-continue skip session=ses_rl_event rate-limit")); i += 1) {
          await Bun.sleep(20)
        }
        expect(
          lines.some(line =>
            line.includes("auto-continue skip session=ses_rl_event rate-limit"),
          ),
        ).toBe(true)
        expect(lines.some(line => line.includes("continue-scheduled session=ses_rl_event"))).toBe(false)
      } finally {
        await cleanup?.()
      }
    })
  })
})

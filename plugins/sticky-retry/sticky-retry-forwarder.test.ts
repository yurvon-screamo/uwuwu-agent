// E2E форвардера sticky-retry на in-process mock-upstream: ретрай 503→200,
// pass-through usage-429 без ретрая и ретрай concurrency-429 (#2875, поверх
// #2786), события статуса, scrub тела ошибки,
// целостность запроса, неутечка заголовка сессии, отсутствие recovered без
// реальных ретраев. Задержки сетки переопределяются опцией delayMs — реальное
// расписание (1мин+) в тест не входит.
import { describe, expect, test } from "bun:test"
import { createProxyHandler, eventLogSuffix } from "./index.ts"
import { isolateLogs } from "./test-logs.ts"
import {
  stripUndefined,
  type RetryStatusEvent,
} from "./contract.ts"

interface RecordedRequest {
  readonly sessionHeader: string | null
  readonly body: string
}

const startUpstream = (respond: (seen: number) => Response | Promise<Response>) => {
  let seen = 0
  const requests: RecordedRequest[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    idleTimeout: 255,
    fetch: async req => {
      seen += 1
      requests.push({
        sessionHeader: req.headers.get("x-sticky-retry-session"),
        body: await req.text(),
      })
      return respond(seen)
    },
  })
  return {
    requests,
    origin: `http://127.0.0.1:${server.port}`,
    stop: () => server.stop(true),
  }
}

const SECRET_BODY = JSON.stringify({
  error: { message: "rate limited for Bearer sk-live1234567890ab quotas" },
})

const USAGE_BODY = JSON.stringify({
  error: {
    code: "1308",
    message: "Usage limit reached for 5 hour. Your limit will reset at 2026-12-20 10:06:36",
  },
})

const CONCURRENCY_BODY = JSON.stringify({
  error: { code: "1302", message: "Rate limit reached for requests" },
})

describe("stripUndefined (контракт payload'а rpc-эмита)", () => {
  test("undefined-ключи вырезаются, определённые остаются", () => {
    const event: RetryStatusEvent = {
      kind: "retry",
      status: 429,
      transport: undefined,
      detail: "rate limited",
      delayMs: undefined,
      attempt: 1,
    }
    const payload = stripUndefined(event)
    expect(payload).toEqual({ kind: "retry", status: 429, detail: "rate limited", attempt: 1 })
    expect(Object.keys(payload)).not.toContain("transport")
    expect(Object.keys(payload)).not.toContain("delayMs")
  })
})

describe("eventLogSuffix (log-tail fallback контракт)", () => {
  test("многострочный detail схлопывается в одну строку", () => {
    const line = eventLogSuffix({
      kind: "retry",
      status: 502,
      attempt: 2,
      delayMs: 120_000,
      detail: "<html>\n  <body>Bad gateway\n</body></html>",
    })
    expect(line).toContain("kind=retry status=502 attempt=2 delay=120000")
    expect(line).not.toContain("\n")
    expect(line).toContain("Bad gateway")
  })
})

describe("createProxyHandler: 503 → retry → 200", () => {
  test("ретраит, эмитит retry×2 + recovered, восстанавливает ответ", async () => {
    const upstream = startUpstream(seen => {
      if (seen <= 2) {
        return Response.json(SECRET_BODY, { status: 503, headers: { "retry-after": "0" } })
      }
      return new Response("ok", { status: 200 })
    })
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(`${upstream.origin}/chat/completions`.replace(
        upstream.origin,
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}`,
      ), {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-sticky-retry-session": "ses_test123",
        },
        body: JSON.stringify({ model: "m", messages: [1, 2, 3] }),
      })
      const response = await isolateLogs(() => handler(request))

      expect(response.status).toBe(200)
      expect(await response.text()).toBe("ok")
      expect(upstream.requests.length).toBe(3)
      for (const seen of upstream.requests) {
        expect(seen.sessionHeader).toBeNull()
        expect(seen.body).toBe(JSON.stringify({ model: "m", messages: [1, 2, 3] }))
      }
      expect(events.map(e => e.kind)).toEqual(["retry", "retry", "recovered"])
      expect(events[0]?.status).toBe(503)
      expect(events[0]?.attempt).toBe(1)
      expect(events[1]?.attempt).toBe(2)
      expect(events[0]?.sessionID).toBe("ses_test123")
      for (const retryEvent of events.slice(0, 2)) {
        expect(retryEvent.detail).toContain("[redacted]")
        expect(retryEvent.detail).not.toContain("sk-live")
      }
      expect(events[2]?.status).toBe(200)
    } finally {
      upstream.stop()
    }
  })

  test("503 ровно один → 200: recovered сразу после первого ретрая", async () => {
    const upstream = startUpstream(seen => {
      if (seen === 1) {
        return Response.json(SECRET_BODY, { status: 503, headers: { "retry-after": "0" } })
      }
      return new Response("ok", { status: 200 })
    })
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      const response = await isolateLogs(() => handler(request))
      expect(response.status).toBe(200)
      expect(events.map(e => e.kind)).toEqual(["retry", "recovered"])
      expect(events[0]?.attempt).toBe(1)
      expect(events[1]?.attempt).toBe(2)
      expect(events[1]?.status).toBe(200)
    } finally {
      upstream.stop()
    }
  })

  test("usage-429 проходит насквозь без ретрая и с истинным телом (#2875)", async () => {
    const upstream = startUpstream(
      () =>
        new Response(USAGE_BODY, {
          status: 429,
          headers: { "content-type": "application/json", "retry-after": "60" },
        }),
    )
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      const response = await isolateLogs(() => handler(request))
      expect(response.status).toBe(429)
      expect(await response.text()).toBe(USAGE_BODY)
      expect(response.headers.get("retry-after")).toBe("60")
      expect(upstream.requests.length).toBe(1)
      expect(events).toEqual([])
    } finally {
      upstream.stop()
    }
  })

  test("concurrency-429 ретраится до 200 (#2875)", async () => {
    const upstream = startUpstream(seen => {
      if (seen === 1) {
        return new Response(CONCURRENCY_BODY, {
          status: 429,
          headers: { "content-type": "application/json" },
        })
      }
      return new Response("ok", { status: 200 })
    })
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      const response = await isolateLogs(() => handler(request))
      expect(response.status).toBe(200)
      expect(await response.text()).toBe("ok")
      expect(upstream.requests.length).toBe(2)
      expect(events.map(e => e.kind)).toEqual(["retry", "recovered"])
      expect(events[0]?.status).toBe(429)
      expect(events[0]?.attempt).toBe(1)
    } finally {
      upstream.stop()
    }
  })

  test("немедленный 200 без ретраев: событий нет", async () => {
    const upstream = startUpstream(() => new Response("fine", { status: 200 }))
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      const response = await isolateLogs(() => handler(request))
      expect(response.status).toBe(200)
      expect(events).toEqual([])
    } finally {
      upstream.stop()
    }
  })

  test("не-retryable 401: честный relay без событий и без чтения тела", async () => {
    const upstream = startUpstream(() => new Response("unauthorized", { status: 401 }))
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      const response = await isolateLogs(() => handler(request))
      expect(response.status).toBe(401)
      expect(await response.text()).toBe("unauthorized")
      expect(upstream.requests.length).toBe(1)
      expect(events).toEqual([])
    } finally {
      upstream.stop()
    }
  })

  test("не-JSON тело 503 тоже scrub'ится", async () => {
    const upstream = startUpstream(seen => {
      if (seen === 1) {
        return new Response("boom https://secret-upstream.internal/path AIzaSyA1234567890abcdefghijklmnopqrstuv", {
          status: 503,
        })
      }
      return new Response("ok", { status: 200 })
    })
    try {
      const events: RetryStatusEvent[] = []
      const handler = createProxyHandler(() => event => events.push(event), { delayMs: () => 5 })
      const request = new Request(
        `http://127.0.0.1/s/${encodeURIComponent(upstream.origin)}/chat/completions`,
        { method: "POST", body: "{}" },
      )
      await isolateLogs(() => handler(request))
      expect(events[0]?.detail).toContain("[url]")
      expect(events[0]?.detail).toContain("[redacted]")
      expect(events[0]?.detail).not.toContain("AIzaSy")
    } finally {
      upstream.stop()
    }
  })
})

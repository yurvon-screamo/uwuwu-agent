// WebSocket-апгрейд через sticky-retry-форвардер: клиент подключается к
// /s/<encoded-upstream>/openai/v1/responses, форвардер обязан пробросить
// соединение до upstream-WS и передавать сообщения в обе стороны.
import { describe, expect, test } from "bun:test"
import { createProxyHandler, startWebSocketTunnel, wsTunnelHeaders } from "./index.ts"
import { isolateLogs } from "./test-logs.ts"

const startUpstreamWs = () => {
  const received: string[] = []
  let authSeen: string | null = null
  const server = Bun.serve<{ tag: string }>({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (req, wsServer) => {
      authSeen = req.headers.get("x-probe-token")
      const ok = wsServer.upgrade(req, { data: { tag: "upstream" } })
      return ok ? undefined : new Response("upgrade failed", { status: 400 })
    },
    websocket: {
      open(ws) {
        ws.send("hello-from-upstream")
      },
      message(_ws, message) {
        received.push(String(message))
      },
    },
  })
  return {
    origin: `http://127.0.0.1:${server.port}`,
    received,
    authSeen: () => authSeen,
    stop: () => server.stop(true),
  }
}

const startProxy = () => {
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (req, wsServer) => {
      if (req.headers.get("upgrade")?.toLowerCase() === "websocket") {
        const ok = wsServer.upgrade(req, {
          data: {
            upstreamUrl: req.url.replace(/^ws:/, "http:"),
            headers: wsTunnelHeaders(req),
          },
        })
        return ok ? undefined : new Response("upgrade refused", { status: 400 })
      }
      return createProxyHandler(() => undefined)(req)
    },
    websocket: startWebSocketTunnel(),
  })
  return {
    origin: `http://127.0.0.1:${server.port}`,
    stop: () => server.stop(true),
  }
}

describe("WebSocket через форвардер", () => {
  test("апгрейд и обмен сообщениями между клиентом и upstream", async () => {
    const upstream = startUpstreamWs()
    const proxy = startProxy()
    try {
      await isolateLogs(async (lines) => {
        const target = `${upstream.origin}/openai/v1`
        const url = `${proxy.origin.replace("http:", "ws:")}/s/${encodeURIComponent(target)}/openai/v1/responses`
        const ws = new WebSocket(url, { headers: { "x-probe-token": "secret-probe" } })
        const first = await new Promise<string>((resolve, reject) => {
          ws.onmessage = (event) => resolve(String(event.data))
          ws.onerror = () => reject(new Error("websocket error"))
        })
        expect(first).toBe("hello-from-upstream")
        ws.send("ping-from-client")
        await Bun.sleep(100)
        expect(upstream.received).toContain("ping-from-client")
        expect(upstream.authSeen()).toBe("secret-probe")
        ws.close()
        // Детерминированный дренаж (#2223 Low): строка закрытия туннеля
        // обязана лечь в коллектор до restore sink в isolateLogs — тогда
        // изоляция держится на сигнале закрытия, а не на таймере хелпера.
        for (let i = 0; i < 100 && !lines.some((line) => line.includes("ws-tunnel upstream closed")); i += 1) {
          await Bun.sleep(20)
        }
        expect(lines.some((line) => line.includes("ws-tunnel upstream closed"))).toBe(true)
      })
    } finally {
      proxy.stop()
      upstream.stop()
    }
  })
})

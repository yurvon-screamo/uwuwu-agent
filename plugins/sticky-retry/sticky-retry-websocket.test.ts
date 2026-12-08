// WebSocket-апгрейд через sticky-retry-форвардер: клиент подключается к
// /s/<encoded-upstream>/openai/v1/responses, форвардер обязан пробросить
// соединение до upstream-WS и передавать сообщения в обе стороны.
import { describe, expect, test } from "bun:test"
import { createProxyHandler, startWebSocketTunnel } from "./index.ts"

const startUpstreamWs = () => {
  const received: string[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (req, wsServer) => {
      const ok = wsServer.upgrade(req, { data: {} })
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
          data: { upstreamUrl: req.url.replace(/^ws:/, "http:") },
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
      const target = `${upstream.origin.replace("http:", "ws:")}/openai/v1/responses`
      const url = `${proxy.origin.replace("http:", "ws:")}/s/${encodeURIComponent(target)}/openai/v1/responses`
      const ws = new WebSocket(url)
      const first = await new Promise<string>((resolve, reject) => {
        ws.onmessage = (event) => resolve(String(event.data))
        ws.onerror = () => reject(new Error("websocket error"))
      })
      expect(first).toBe("hello-from-upstream")
      ws.send("ping-from-client")
      await Bun.sleep(100)
      expect(upstream.received).toContain("ping-from-client")
      ws.close()
    } finally {
      proxy.stop()
      upstream.stop()
    }
  })
})

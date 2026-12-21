import { Plugin } from "@opencode/plugin"
import { appendFileSync, mkdirSync } from "node:fs"
import { dirname } from "node:path"
import {
  RETRY_AFTER_CAP_MS,
  RETRY_RPC,
  type RetryStatusEvent,
  extractErrorDetail,
  scrubDetail,
  stripUndefined,
} from "./contract"

export { RETRY_AFTER_CAP_MS } from "./contract"

// sticky-retry — infinite provider retries for OpenCode V2.
//
// Port of the V1 plugin opencode-sticky-retry (ronanhansel, MIT) to the V2
// plugin API. The V1 approach (wrapping globalThis.fetch) is impossible in
// V2: provider requests bypass a runtime-patched fetch (verified
// empirically). Instead this plugin:
//
//   1. rewrites every model request baseURL (session.hook "model.request",
//      a documented mutable field) to a tiny in-process HTTP forwarder
//      (Bun.serve on 127.0.0.1), and
//   2. the forwarder retries transport errors, 408 and 5xx forever,
//      passing everything else straight through, streaming responses back.
//      HTTP 429 splits by provider body (#2875): a USAGE limit (zai 1308,
//      "Usage limit reached for 5 hour") is yielded back to OpenCode (fail
//      fast) — the uwuwu server reads the terminal error from the session
//      journal and switches the session to the alias fallback model
//      (#2786); retrying it here hid the error forever and hung the session
//      on the dead model. A CONCURRENCY/requests limit (zai 1302, "Rate
//      limit reached for requests"; "rate_limit_error") is a short window:
//      the forwarder keeps retrying it on the same schedule instead.
//   3. a session.hook("retry") fallback covers traffic that bypasses the
//      forwarder (websocket transports, packages ignoring baseURL, mid-
//      stream breaks after 200). OpenCode's built-in cap there is 5
//      attempts (measured) — retries use the same delay schedule. For a
//      usage-limit 429 the hook explicitly stops the retry (decision
//      retry:false); a concurrency 429 retries like any transient (#2875).
//   4. auto-continue: OpenCode kills a model stream after ~480s without
//      content (SSE pings do not reset the watchdog, measured) and its
//      retry pipeline caps at 5 dispatches, so one provider outage is
//      absorbed autonomously for roughly an hour. When the session then
//      fails with a TRANSIENT error (network / timeout / 5xx — never
//      deterministic 4xx and never a usage limit: that belongs to the
//      uwuwu server fallback, #2786; a concurrency limit is transient
//      again, #2875), the plugin re-prompts the session
//      itself and the fight continues indefinitely. Completed tool calls
//      are history and never re-run; a user interrupt disables
//      auto-continue for that session until the next user prompt.
//
// Delays: 1, 2, 3, 5, 7, 10, 15 minutes, then every 15 minutes. A larger
// Retry-After header (seconds or HTTP-date) wins over the schedule
// (+1s buffer, capped at 30 min). A closed connection aborts the retry loop
// immediately (request.signal / stream cancel / enqueue failure — all
// verified). A session interrupt (Esc) does not close OpenCode's dispatch
// connection: the in-flight loop then ends with OpenCode's ~480s watchdog
// and auto-continue respects the interrupt.
//
// Relay semantics: the first upstream attempt happens before the response is
// committed, so non-retryable errors (400/401/404 ...) reach OpenCode with
// their true status. Only after a retryable failure does an SSE request get
// a committed 200 + text/event-stream response that interleaves SSE ping
// events while retrying — they keep both HTTP parties from killing an idle
// connection during long waits (OpenCode's content watchdog still kills the
// stream after ~480s; the auto-continue layer takes over from there).
// Non-SSE requests wait inside the handler and relay the final response
// truthfully (bounded by the server's pending-handler patience, which the
// E2E suite measures).
//
//   5. status events: every retry decision, recovery and give-up is emitted
//      through an RPC port ("sticky-retry", event "status") for the TUI
//      companion plugin — footer line + toasts (see ./contract.ts and
//      ./tui.tsx). Provider error bodies are attached, scrubbed to 400
//      chars. The log lines below carry the same fields as a machine-
//      readable suffix `| kind=... status=... ...` so the TUI can fall
//      back to tailing this file if the RPC channel is unavailable.
//
// Known limitations (deliberate):
//   - While the forwarder retries, the session looks busy; retry status is
//     visible in the log file (LOG_PATH below) and via the RPC events.
//   - Request bodies are buffered once to make retries replayable; very
//     large streaming request bodies are not supported (LLM JSON is fine).
//   - A retried POST whose request actually reached the provider may be
//     billed twice — the standard tradeoff of every retry tool.
//   - The forwarder binds 127.0.0.1 with an ephemeral port and forwards to
//     any http/https URL encoded in its path: on a shared multi-user host
//     every local user could use it as an egress forwarder. It stores no
//     secrets itself.
//   - The forwarder lives for the server process lifetime (created once,
//     never stopped on plugin unload).
//   - Non-SSE requests relay through a pending handler: Bun.serve drops an
//     idle connection after 255s, so non-SSE retry pauses above ~4 minutes
//     end with a clean abort instead of a retried answer. Model calls are
//     SSE; this bound only matters for exotic non-streaming traffic.

const LOG_DIR = `${process.env.HOME ?? "."}/.local/share/opencode/log`
const LOG_PATH = `${LOG_DIR}/sticky-retry.log`
/** Test seam: a sink installed here replaces the file write, so tests never
 *  touch the real incident log (same singleton pattern as the other guards). */
const LOG_SINK_GUARD = Symbol.for("sticky-retry.log-sink")

/** Delay schedule in ms: 1, 2, 3, 5, 7, 10, 15 min — then 15 min forever. */
export const SCHEDULE_MS = [60_000, 120_000, 180_000, 300_000, 420_000, 600_000, 900_000] as const
export const RETRY_AFTER_BUFFER_MS = 1_000
const KEEPALIVE_INTERVAL_MS = 30_000
/** OpenCode's silent-stream watchdog kills a legitimate model stream after
 *  ~480s, so a retrying proxy stream older than this cap is serving an
 *  abandoned connection (interrupted or orphaned session that never closed
 *  it). The check runs after each sleep, so the worst-case cleanup bound is
 *  this cap plus one full schedule pause (~35 minutes). */
const STREAM_MAX_LIFETIME_MS = 20 * 60_000
const PATH_PREFIX = "/s/"
const RETRYABLE_STATUSES = new Set([408])

/** Статус 429 сам по себе класс не говорит: решает тело (#2875). */
export const isRateLimitStatus = (status: number | undefined): boolean => status === 429

/** Класс провайдерного 429 по телу/тексту ошибки: usage — окно в часы
 *  (1308), concurrency — запросы/конкурентность (1302, rate_limit_error),
 *  unknown — сигнатур нет. Usage старше concurrency при обоих маркерах. */
export type LimitClass = "usage" | "concurrency" | "unknown"

export const classifyLimitText = (text: string): LimitClass => {
  const t = text.toLowerCase().replace(/[-_]/g, " ")
  const code = t.match(/"code"\s*:\s*"?(\d+)/)?.[1]
  if (code === "1308" || t.includes("usage limit")) return "usage"
  if (
    code === "1302" ||
    t.includes("rate limit") ||
    t.includes("too many requests")
  ) {
    return "concurrency"
  }
  return "unknown"
}
/** Threading sessionID to the forwarder: added by the model.request hook,
 *  stripped in prepareUpstream before the request reaches the provider. */
const SESSION_HEADER = "x-sticky-retry-session"
const DETAIL_BODY_READ_CHARS = 4 * 1024

/** UI/log event sink. undefined = RPC unavailable, log-only (TUI falls back
 *  to tailing the log file). */
type Emit = (event: RetryStatusEvent) => void
type EmitSupplier = () => Emit | undefined

/** Test seam: real time uses the retry decision's delay; the e2e suite
 *  overrides it to keep the forwarder's schedule out of test time. */
export interface ProxyEmitOptions {
  readonly delayMs?: (decision: { retry: boolean; delayMs: number }) => number
}

const emitOrLog = (emit: Emit | undefined, base: string, event: RetryStatusEvent): void => {
  if (emit !== undefined) {
    try {
      emit(event)
    } catch {
      // UI events must never break traffic
    }
  }
  log(`${base} ${eventLogSuffix(event)}`)
}

/** Machine-readable suffix parsed by the TUI log-tail fallback. detail and
 *  transport are flattened to one line: multi-line CDN error bodies would
 *  otherwise shred the suffix the parser depends on. */
const oneLine = (text: string): string => text.replace(/\s+/g, " ").trim()
export const eventLogSuffix = (event: RetryStatusEvent): string => {
  const detail = event.detail !== undefined ? ` detail=${oneLine(event.detail)}` : ""
  const transport = event.transport !== undefined ? ` transport=${oneLine(event.transport)}` : ""
  return `| kind=${event.kind} status=${event.status ?? "-"} attempt=${event.attempt ?? "-"} delay=${event.delayMs ?? "-"}${detail}${transport}${event.sessionID !== undefined ? ` session=${event.sessionID}` : ""}`
}

const log = (message: string): void => {
  const sink = (globalThis as { [key: symbol]: unknown })[LOG_SINK_GUARD] as
    | ((line: string) => void)
    | undefined
  if (sink !== undefined) {
    sink(message)
    return
  }
  try {
    appendFileSync(LOG_PATH, `${new Date().toISOString()} ${message}\n`)
  } catch {
    // logging must never break traffic
  }
}

const originAndPath = (url: string): string => {
  try {
    const parsed = new URL(url)
    return parsed.origin + parsed.pathname
  } catch {
    return url
  }
}

export const scheduleDelayMs = (attempt: number): number =>
  SCHEDULE_MS[Math.min(Math.max(attempt, 1), SCHEDULE_MS.length) - 1]

/** Parse Retry-After (delay-seconds or HTTP-date) into a delay in ms. */
export const parseRetryAfterMs = (
  header: string | null,
  now = Date.now(),
): number | undefined => {
  if (header === null || header.trim() === "") return undefined
  const trimmed = header.trim()
  const asNumber = Number(trimmed)
  if (Number.isFinite(asNumber)) return Math.max(0, asNumber * 1000)
  const asDate = Date.parse(trimmed)
  if (!Number.isNaN(asDate)) return Math.max(0, asDate - now)
  return undefined
}

export interface DecideInput {
  readonly status?: number
  /** Тело ответа провайдера для классификации 429 (#2875); без него 429 — yield. */
  readonly bodyText?: string
  readonly transportError?: boolean
  readonly retryAfterMs?: number
  readonly attempt: number
}

export interface DecideResult {
  readonly retry: boolean
  readonly delayMs: number
}

export const isRetryableStatus = (status: number): boolean =>
  RETRYABLE_STATUSES.has(status) || status >= 500

/** Retry policy: transport errors and 408/5xx retry with the schedule;
 *  a larger Retry-After wins (+buffer, capped). 429 splits by body (#2875):
 *  concurrency retries on the same schedule; usage/unknown passes through
 *  to the uwuwu server fallback (#2786). Everything else passes through. */
export const decide = (input: DecideInput): DecideResult => {
  if (input.transportError === true) {
    return { retry: true, delayMs: scheduleDelayMs(input.attempt) }
  }
  if (input.status === 429) {
    const cls =
      input.bodyText !== undefined ? classifyLimitText(input.bodyText) : "unknown"
    if (cls !== "concurrency") {
      return { retry: false, delayMs: 0 }
    }
  } else if (input.status === undefined || !isRetryableStatus(input.status)) {
    return { retry: false, delayMs: 0 }
  }
  const scheduled = scheduleDelayMs(input.attempt)
  const hinted =
    input.retryAfterMs === undefined
      ? scheduled
      : Math.min(Math.max(input.retryAfterMs + RETRY_AFTER_BUFFER_MS, scheduled), RETRY_AFTER_CAP_MS)
  return { retry: true, delayMs: hinted }
}

/** Rebuild the upstream URL: encoded target base + the path the provider SDK
 *  appended after the prefix. Concat semantics match what the SDK did with
 *  the original base; a trailing-slash base avoids a duplicate slash. */
export const buildUpstreamUrl = (targetBase: string, appendedPath: string): string => {
  if (appendedPath === "") return targetBase
  const base = targetBase.endsWith("/") && appendedPath.startsWith("/")
    ? targetBase.slice(0, -1)
    : targetBase
  return base + appendedPath
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms))

/** Sleep that rejects immediately when the signal aborts (user interrupt /
 *  client disconnect) so retry loops never outlive their connection. */
export const abortableSleep = (ms: number, signal: AbortSignal): Promise<void> =>
  new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(signal.reason ?? new DOMException("Aborted", "AbortError"))
      return
    }
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort)
      resolve()
    }, ms)
    const onAbort = () => {
      clearTimeout(timer)
      reject(signal.reason ?? new DOMException("Aborted", "AbortError"))
    }
    signal.addEventListener("abort", onAbort, { once: true })
  })

/** URLs inside logged error strings may carry query secrets — scrub them. */
export const scrubErrorText = (error: unknown): string =>
  String(error)
    .replace(/https?:\/\/\S+/g, "[url]")
    .slice(0, 160)

interface ProxyHandle {
  readonly port: number
}

/** Bounded read of a provider error body. Retryable responses are discarded
 *  right after this (they are never relayed), so consuming the stream is safe. */
const readBoundedText = async (
  upstream: { readonly body: ReadableStream<Uint8Array> | null },
): Promise<string | undefined> => {
  try {
    const body = upstream.body
    if (body === null) return undefined
    const reader = body.getReader()
    const decoder = new TextDecoder()
    let text = ""
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      text += decoder.decode(value, { stream: true })
      if (text.length >= DETAIL_BODY_READ_CHARS) {
        void reader.cancel().catch(() => {})
        break
      }
    }
    return text
  } catch {
    return undefined
  }
}

const readBodyDetail = async (upstream: Response): Promise<string | undefined> => {
  const text = await readBoundedText(upstream)
  return text === undefined ? undefined : extractErrorDetail(text)
}

interface TunnelData {
  readonly upstreamUrl: string
  readonly headers: Record<string, string>
}

/** Hop-by-hop / WS-handshake headers must not be copied onto the upstream
 *  socket: Bun generates its own key/version and manages the handshake.
 *  Everything else (authorization, cookies, provider headers) is required —
 *  without it the upstream answers 401 on upgrade. */
const WS_HANDSHAKE_HEADERS = new Set([
  "host",
  "connection",
  "upgrade",
  "sec-websocket-key",
  "sec-websocket-version",
  "sec-websocket-extensions",
  "sec-websocket-protocol",
  "content-length",
  "transfer-encoding",
  SESSION_HEADER,
])

export const wsTunnelHeaders = (request: Request): Record<string, string> => {
  const result: Record<string, string> = {}
  for (const [name, value] of request.headers.entries()) {
    if (!WS_HANDSHAKE_HEADERS.has(name.toLowerCase())) result[name] = value
  }
  return result
}

/** WebSocket tunnel: the model.request rewrite also rewrites WS endpoints
 *  (opencode-go /responses uses the Responses API over WebSocket). Bun.serve
 *  can upgrade only with a `websocket` handler registered, and the HTTP
 *  handler cannot relay a 101 itself — so pair each incoming socket with an
 *  upstream one and pump frames both ways. No retry semantics here: a broken
 *  WS is handed back to OpenCode's own retry pipeline. */
type IncomingSocket = import("bun").ServerWebSocket<TunnelData>

export const startWebSocketTunnel = (): import("bun").WebSocketHandler<TunnelData> => {
  const upstreams = new WeakMap<IncomingSocket, WebSocket>()
  const closeBoth = (incoming: IncomingSocket, code: number, reason: string): void => {
    const upstream = upstreams.get(incoming)
    try { incoming.close(code, reason) } catch { /* already gone */ }
    try { upstream?.close(code, reason) } catch { /* already gone */ }
    upstreams.delete(incoming)
  }
  return {
    data: { upstreamUrl: "" } as TunnelData,
    open(incoming) {
      const parsed = parseProxyPath(incoming.data.upstreamUrl)
      if (parsed === null) {
        incoming.close(1008, "sticky-retry: invalid tunnel target")
        return
      }
      // model.request rewrites baseURL to https://… even for WS requests:
      // the SDK turns it into ws:// only when it builds the socket, so the
      // encoded target in our path stays http(s). Normalize it here.
      const base = parsed.targetBase.replace(/^http:\/\//i, "ws://").replace(/^https:\/\//i, "wss://")
      if (!/^wss?:\/\//i.test(base)) {
        incoming.close(1008, "sticky-retry: invalid tunnel target")
        return
      }
      const upstreamUrl = buildUpstreamUrl(base, parsed.appendedPath)
      log(`ws-tunnel ${originAndPath(upstreamUrl)} headers=${Object.keys(incoming.data.headers).join(",") || "-"}`)
      // Global DOM types win over Bun's overload in this tsconfig; the runtime
      // accepts Bun.WebSocketOptions with headers (verified by the tunnel pin).
      const upstream = new WebSocket(upstreamUrl, { headers: incoming.data.headers } as unknown as string[])
      upstreams.set(incoming, upstream)
      upstream.onmessage = (event) => {
        if (incoming.readyState === WebSocket.OPEN) incoming.send(event.data as string | ArrayBuffer | Uint8Array)
      }
      upstream.onclose = (event) => {
        log(`ws-tunnel upstream closed code=${event.code} reason=${oneLine(event.reason)} url=${originAndPath(upstreamUrl)}`)
        closeBoth(incoming, 1000, "upstream closed")
      }
      upstream.onerror = () => {
        log(`ws-tunnel upstream error url=${originAndPath(upstreamUrl)}`)
        closeBoth(incoming, 1011, "upstream error")
      }
    },
    message(incoming, message) {
      const upstream = upstreams.get(incoming)
      if (upstream === undefined) return
      if (upstream.readyState === WebSocket.OPEN) {
        upstream.send(message as string | ArrayBuffer | Uint8Array)
      } else {
        closeBoth(incoming, 1011, "upstream not open")
      }
    },
    close(incoming) {
      closeBoth(incoming, 1000, "client closed")
    },
  }
}

/** Start the forwarder once per process (plugin setup runs per location). */
const startProxy = (emitSupplier: EmitSupplier): ProxyHandle | null => {
  try {
    mkdirSync(dirname(LOG_PATH), { recursive: true })
    const server = Bun.serve<TunnelData>({
      hostname: "127.0.0.1",
      port: 0,
      idleTimeout: 255,
      fetch: (request, wsServer) => {
        const upgradeHeader = request.headers.get("upgrade")
        if (upgradeHeader !== null && upgradeHeader.toLowerCase() === "websocket") {
          const ok = wsServer.upgrade(request, {
            data: {
              upstreamUrl: request.url,
              headers: wsTunnelHeaders(request),
            } as TunnelData,
          })
          return ok ? undefined : new Response("sticky-retry: upgrade refused", { status: 400 })
        }
        return createProxyHandler(emitSupplier)(request)
      },
      websocket: startWebSocketTunnel(),
    })
    if (server.port === undefined) throw new Error("Bun.serve returned no port")
    log(`proxy listening on 127.0.0.1:${server.port}`)
    return { port: server.port }
  } catch (error) {
    log(`proxy failed to start — plugin inert, traffic unchanged (${String(error)})`)
    return null
  }
}

interface PreparedRequest {
  readonly upstreamUrl: string
  readonly displayUrl: string
  readonly method: string
  readonly headers: Headers
  readonly bodyBuffer: ArrayBuffer | undefined
  readonly abort: AbortController
  readonly sessionID: string | undefined
}

const prepareUpstream = async (request: Request): Promise<PreparedRequest | null> => {
  const parsed = parseProxyPath(request.url)
  if (parsed === null) return null
  if (!/^https?:\/\//i.test(parsed.targetBase)) return null
  const upstreamUrl = buildUpstreamUrl(parsed.targetBase, parsed.appendedPath)
  const method = request.method.toUpperCase()
  const hasBody = method !== "GET" && method !== "HEAD"
  const headers = new Headers(request.headers)
  headers.delete("host")
  headers.delete("connection")
  const sessionID = headers.get(SESSION_HEADER) ?? undefined
  headers.delete(SESSION_HEADER)
  const abort = new AbortController()
  // Client disconnect must stop the retry loop on BOTH relay paths; the SSE
  // stream cancel() below is the second, belt-and-suspenders trigger.
  const incomingSignal = (request as Request & { signal?: AbortSignal }).signal
  if (incomingSignal !== undefined) {
    const onDisconnect = () => abort.abort()
    incomingSignal.addEventListener("abort", onDisconnect, { once: true })
  }
  return {
    upstreamUrl,
    displayUrl: originAndPath(upstreamUrl),
    method,
    headers,
    bodyBuffer: hasBody ? await request.arrayBuffer() : undefined,
    abort,
    sessionID,
  }
}

const fetchUpstream = (prepared: PreparedRequest): Promise<Response> =>
  fetch(prepared.upstreamUrl, {
    method: prepared.method,
    headers: prepared.headers,
    body: prepared.bodyBuffer === undefined ? undefined : prepared.bodyBuffer.slice(0),
    redirect: "manual",
    signal: prepared.abort.signal,
  })

const upstreamDecision = async (
  upstream: Response,
  attempt: number,
): Promise<DecideResult> => {
  // 429: класс решает тело (#2875) — смотрим клон, оригинал не трогаем,
  // чтобы pass-through мог отдать его OpenCode как есть.
  const bodyText =
    upstream.status === 429 ? await readBoundedText(upstream.clone()) : undefined
  return decide({
    status: upstream.status,
    bodyText,
    retryAfterMs: parseRetryAfterMs(upstream.headers.get("retry-after")),
    attempt,
  })
}

export const createProxyHandler =
  (emitSupplier: EmitSupplier, options: ProxyEmitOptions = {}) =>
  async (request: Request): Promise<Response> => {
    const prepared = await prepareUpstream(request)
    if (prepared === null) {
      return new Response("sticky-retry: unknown path or scheme", { status: 404 })
    }

    const wantsSse = (request.headers.get("accept") ?? "").includes("text/event-stream")
    const delayOf = (decision: { retry: boolean; delayMs: number }): number =>
      options.delayMs !== undefined ? options.delayMs(decision) : decision.delayMs
    const enterRetryLoop = async (
      base: string,
      fields: { status?: number; detail?: string; transport?: string },
      attempt: number,
      decision: { retry: boolean; delayMs: number },
    ): Promise<Response> => {
      const delayMs = delayOf(decision)
      emitOrLog(emitSupplier(), base, {
        kind: "retry",
        status: fields.status,
        detail: fields.detail,
        transport: fields.transport,
        attempt,
        delayMs,
        url: prepared.displayUrl,
        sessionID: prepared.sessionID,
      })
      return wantsSse
        ? retryingSseResponse(prepared, emitSupplier, delayOf, attempt + 1, delayMs)
        : retryThenRelay(prepared, emitSupplier, delayOf, attempt + 1, delayMs)
    }

    // First attempt before committing any response bytes: non-retryable
    // statuses must reach the caller with their true status and headers.
    let upstream: Response
    try {
      upstream = await fetchUpstream(prepared)
    } catch (error) {
      if (prepared.abort.signal.aborted) return new Response("aborted", { status: 499 })
      const decision = decide({ transportError: true, attempt: 1 })
      return enterRetryLoop(
        `retry transport="${scrubErrorText(error)}" attempt=1 next=${Math.round(decision.delayMs / 1000)}s url=${prepared.displayUrl}`,
        { transport: scrubDetail(String(error)) },
        1,
        decision,
      )
    }
    const decision = await upstreamDecision(upstream, 1)
    if (!decision.retry) {
      log(`pass status=${upstream.status} attempt=1 url=${prepared.displayUrl}`)
      return relayResponse(upstream)
    }
    const detail = await readBodyDetail(upstream)
    return enterRetryLoop(
      `retry status=${upstream.status} attempt=1 next=${Math.round(decision.delayMs / 1000)}s url=${prepared.displayUrl}`,
      { status: upstream.status, detail },
      1,
      decision,
    )
  }

/** Non-SSE path: the whole retry loop runs inside the handler, then the
 *  final response (whatever its status) is relayed truthfully. Every sleep
 *  is the delay of the PREVIOUS retry decision (schedule or Retry-After)
 *  and aborts as soon as the caller disconnects. */
const retryThenRelay = async (
  prepared: PreparedRequest,
  emitSupplier: EmitSupplier,
  delayOf: (decision: { retry: boolean; delayMs: number }) => number,
  nextAttempt: number,
  firstDelayMs: number,
): Promise<Response> => {
  let pendingDelayMs = firstDelayMs
  const bornAt = Date.now()
  // Entering the loop means attempt 1 already failed and emitted retry:
  // a recovery here is always a real recovery.
  let hadRetry = true
  for (let attempt = nextAttempt; ; attempt += 1) {
    try {
      await abortableSleep(pendingDelayMs, prepared.abort.signal)
    } catch {
      return new Response("aborted", { status: 499 })
    }
    if (Date.now() - bornAt > STREAM_MAX_LIFETIME_MS) {
      emitOrLog(emitSupplier(), `give-up stale-stream attempt=${attempt} url=${prepared.displayUrl}`, {
        kind: "give-up",
        transport: "stream lifetime cap",
        attempt,
        url: prepared.displayUrl,
        sessionID: prepared.sessionID,
      })
      return new Response("sticky-retry: stream lifetime cap", { status: 504 })
    }
    try {
      const upstream = await fetchUpstream(prepared)
      const decision = await upstreamDecision(upstream, attempt)
      if (!decision.retry) {
        log(`pass status=${upstream.status} attempt=${attempt} url=${prepared.displayUrl}`)
        if (hadRetry) {
          emitOrLog(emitSupplier(), `recovered status=${upstream.status} attempt=${attempt} url=${prepared.displayUrl}`, {
            kind: "recovered",
            status: upstream.status,
            attempt,
            url: prepared.displayUrl,
            sessionID: prepared.sessionID,
          })
        }
        return relayResponse(upstream)
      }
      pendingDelayMs = delayOf(decision)
      const detail = await readBodyDetail(upstream)
      emitOrLog(
        emitSupplier(),
        `retry status=${upstream.status} attempt=${attempt} next=${Math.round(decision.delayMs / 1000)}s url=${prepared.displayUrl}`,
        {
          kind: "retry",
          status: upstream.status,
          detail,
          attempt,
          delayMs: pendingDelayMs,
          url: prepared.displayUrl,
          sessionID: prepared.sessionID,
        },
      )
    } catch (error) {
      if (prepared.abort.signal.aborted) return new Response("aborted", { status: 499 })
      pendingDelayMs = delayOf(decide({ transportError: true, attempt }))
      emitOrLog(
        emitSupplier(),
        `retry transport="${scrubErrorText(error)}" attempt=${attempt} next=${Math.round(pendingDelayMs / 1000)}s url=${prepared.displayUrl}`,
        {
          kind: "retry",
          transport: scrubDetail(String(error)),
          attempt,
          delayMs: pendingDelayMs,
          url: prepared.displayUrl,
          sessionID: prepared.sessionID,
        },
      )
    }
  }
}

/** SSE path: commit 200 + event-stream immediately, keep the connection
 *  warm with SSE ping events, retry until success, then pipe the body.
 *  Every sleep is the previous decision's delay (schedule or Retry-After)
 *  and aborts on client disconnect. A non-retryable status mid-loop ends
 *  the stream abruptly: the caller sees a broken stream and falls back to
 *  OpenCode's own retry pipeline. */
const retryingSseResponse = (
  prepared: PreparedRequest,
  emitSupplier: EmitSupplier,
  delayOf: (decision: { retry: boolean; delayMs: number }) => number,
  nextAttempt: number,
  firstDelayMs: number,
): Response => {
  const encoder = new TextEncoder()
  const stream = new ReadableStream<Uint8Array>({
    async start(controller) {
      // SSE comment lines don't reset OpenCode's silent-stream watchdog
      // (measured: streams with comment-only keepalives are killed after
      // ~480s), so keepalives are real ping events. eventsource-parser
      // accepts them and provider parsers ignore unknown event names.
      // Client-disconnect detection chain (all three verified in an
      // isolated Bun.serve experiment): the incoming request.signal aborts,
      // the stream cancel() fires, and the next enqueue throws. Note that
      // an OpenCode session interrupt does NOT close its dispatch
      // connection — the loop then ends with OpenCode's own ~480s
      // silent-stream watchdog, and auto-continue honors the interrupt.
      const keepalive = setInterval(() => {
        try {
          controller.enqueue(encoder.encode("event: ping\ndata: {\"type\":\"ping\"}\n\n"))
        } catch {
          // The client is gone: stop the keepalives AND abort the retry
          // loop, otherwise it would sleep and retry into a dead socket.
          clearInterval(keepalive)
          prepared.abort.abort()
        }
      }, KEEPALIVE_INTERVAL_MS)
      let pendingDelayMs = firstDelayMs
      const bornAt = Date.now()
      // Mid-body break tracking: bytes already piped to the client make a
      // retry impossible (a second response would go into the same stream).
      let streamedBytes = 0
      // Entering the loop means attempt 1 already failed and emitted retry:
      // a recovery here is always a real recovery.
      let hadRetry = true
      try {
        for (let attempt = nextAttempt; ; attempt += 1) {
          try {
            await abortableSleep(pendingDelayMs, prepared.abort.signal)
          } catch {
            return
          }
          if (Date.now() - bornAt > STREAM_MAX_LIFETIME_MS) {
            emitOrLog(emitSupplier(), `give-up stale-stream attempt=${attempt} url=${prepared.displayUrl}`, {
              kind: "give-up",
              transport: "stream lifetime cap",
              attempt,
              url: prepared.displayUrl,
              sessionID: prepared.sessionID,
            })
            return
          }
          try {
            const upstream = await fetchUpstream(prepared)
            const decision = await upstreamDecision(upstream, attempt)
            if (!decision.retry) {
              if (upstream.ok) {
                if (hadRetry) {
                  emitOrLog(emitSupplier(), `recovered status=${upstream.status} attempt=${attempt} url=${prepared.displayUrl}`, {
                    kind: "recovered",
                    status: upstream.status,
                    attempt,
                    url: prepared.displayUrl,
                    sessionID: prepared.sessionID,
                  })
                } else {
                  log(`pass status=${upstream.status} attempt=${attempt} url=${prepared.displayUrl}`)
                }
                await pipeBody(upstream, controller, (t) => { streamedBytes = t })
                return
              }
              emitOrLog(
                emitSupplier(),
                `give-up status=${upstream.status} attempt=${attempt} stream-closed url=${prepared.displayUrl}`,
                {
                  kind: "give-up",
                  status: upstream.status,
                  detail: await readBodyDetail(upstream),
                  attempt,
                  url: prepared.displayUrl,
                  sessionID: prepared.sessionID,
                },
              )
              return
            }
            pendingDelayMs = delayOf(decision)
            const detail = await readBodyDetail(upstream)
            emitOrLog(
              emitSupplier(),
              `retry status=${upstream.status} attempt=${attempt} next=${Math.round(decision.delayMs / 1000)}s url=${prepared.displayUrl}`,
              {
                kind: "retry",
                status: upstream.status,
                detail,
                attempt,
                delayMs: pendingDelayMs,
                url: prepared.displayUrl,
                sessionID: prepared.sessionID,
              },
            )
          } catch (error) {
            if (prepared.abort.signal.aborted) return
            // Mid-body break: bytes already went to the client — retrying
            // would pipe a full second response into the same stream.
            // Give up; the client's own retry pipeline handles recovery.
            if (streamedBytes > 0) {
              emitOrLog(
                emitSupplier(),
                `give-up mid-body transport="${scrubErrorText(error)}" attempt=${attempt} streamed=${streamedBytes} url=${prepared.displayUrl}`,
                {
                  kind: "give-up",
                  transport: scrubDetail(String(error)),
                  attempt,
                  url: prepared.displayUrl,
                  sessionID: prepared.sessionID,
                },
              )
              return
            }
            pendingDelayMs = delayOf(decide({ transportError: true, attempt }))
            emitOrLog(
              emitSupplier(),
              `retry transport="${scrubErrorText(error)}" attempt=${attempt} next=${Math.round(pendingDelayMs / 1000)}s url=${prepared.displayUrl}`,
              {
                kind: "retry",
                transport: scrubDetail(String(error)),
                attempt,
                delayMs: pendingDelayMs,
                url: prepared.displayUrl,
                sessionID: prepared.sessionID,
              },
            )
          }
        }
      } finally {
        clearInterval(keepalive)
        try {
          controller.close()
        } catch {
          // caller already gone
        }
      }
    },
    cancel() {
      prepared.abort.abort()
    },
  })
  return new Response(stream, { status: 200, headers: { "content-type": "text/event-stream" } })
}

/** Bun's fetch auto-decompresses the upstream body while its headers still
 *  advertise the encoding — dropping both prevents a corrupted relay. */
export const relayResponse = (upstream: Response): Response => {
  const headers = new Headers(upstream.headers)
  headers.delete("content-encoding")
  headers.delete("content-length")
  return new Response(upstream.body, {
    status: upstream.status,
    statusText: upstream.statusText,
    headers,
  })
}

const pipeBody = async (
  upstream: Response,
  controller: ReadableStreamDefaultController<Uint8Array>,
  onBytes?: (total: number) => void,
): Promise<void> => {
  if (upstream.body === null) return
  const reader = upstream.body.getReader()
  let total = 0
  for (;;) {
    const { done, value } = await reader.read()
    if (done) return
    if (value !== undefined) {
      controller.enqueue(value)
      total += value.byteLength
      if (onBytes) onBytes(total)
    }
  }
}

const parseProxyPath = (
  requestUrl: string,
): { targetBase: string; appendedPath: string } | null => {
  let parsed: URL
  try {
    parsed = new URL(requestUrl)
  } catch {
    return null
  }
  if (!parsed.pathname.startsWith(PATH_PREFIX)) return null
  const afterPrefix = parsed.pathname.slice(PATH_PREFIX.length)
  const nextSlash = afterPrefix.indexOf("/")
  if (nextSlash === -1) return null
  const encoded = afterPrefix.slice(0, nextSlash)
  const appendedPath = afterPrefix.slice(nextSlash) + parsed.search
  try {
    return { targetBase: decodeURIComponent(encoded), appendedPath }
  } catch {
    return null
  }
}

const PROXY_GUARD = Symbol.for("sticky-retry.proxy")
const RPC_GUARD = Symbol.for("sticky-retry.rpc")
const AUTO_CONTINUE_GUARD = Symbol.for("sticky-retry.auto-continue")
const BYPASS_GUARD = Symbol.for("sticky-retry.bypass")

/** opencode-go goes straight to the provider: owner's order 09.12.2026.
 *  Its Responses WebSocket needs a workspace key we cannot supply, so the
 *  plugin must not touch its baseURL, retry decision or auto-continue. */
const BYPASS_PROVIDERS = new Set(["opencode-go"])

export const isBypassedProvider = (providerID: string): boolean =>
  BYPASS_PROVIDERS.has(providerID)

export interface BypassTracker {
  /** true только при первом входе сессии в обход; признак нужен тестам и
   *  диагностике — саму строку журнала пишет `note` через сток, а хуки
   *  возвращаемое значение не используют. */
  note(sessionID: string, providerID: string, modelID?: string): boolean
  has(sessionID: string): boolean
}

export const createBypassTracker = (sink: (line: string) => void = log): BypassTracker => {
  const sessions = new Set<string>()
  return {
    note(sessionID, providerID, modelID) {
      if (!isBypassedProvider(providerID)) {
        sessions.delete(sessionID)
        return false
      }
      if (sessions.has(sessionID)) return false
      sessions.add(sessionID)
      sink(`bypass ${providerID}${modelID === undefined ? "" : `/${modelID}`} session=${sessionID}`)
      return true
    },
    has(sessionID) {
      return sessions.has(sessionID)
    },
  }
}

const AUTO_CONTINUE_DEDUPE_MS = 15_000
const AUTO_CONTINUE_STATE_TTL_MS = 2 * 60 * 60_000
/** Safety bound: orphaned sessions (killed CLI, forgotten tabs) must not
 *  burn provider credits forever; 50 consecutive continues with the growing
 *  schedule covers roughly half a day of fast failures and multiple days
 *  of long outages. Raise it if you truly want unbounded auto-continue. */
const MAX_AUTO_CONTINUES = 50
const TRANSIENT_ERROR = /transport|timeout|overload|server|stream|network|econn|fetch|invalid-output/i
/** Ошибка провайдера глазами классификации лимита (#2875). */
export interface LimitFailureError {
  readonly type: string
  readonly status?: number
  readonly message?: string
  readonly response?: { readonly body?: string }
}

/** Текст для классификации: тип + message + тело ответа провайдера. */
export const limitFailureText = (error: LimitFailureError): string =>
  `${error.type} ${error.message ?? ""} ${error.response?.body ?? ""}`

/** Класс лимита ошибки: сначала текст (usage старше concurrency), затем
 *  консервативный фолбэк — голый 429 без текста отдаём серверу как usage
 *  (#2786), чтобы не висеть на мёртвом окне. */
export const classifyLimitFailure = (error: LimitFailureError): LimitClass => {
  const cls = classifyLimitText(limitFailureText(error))
  if (cls !== "unknown") return cls
  if (error.status === 429) return "usage"
  return "unknown"
}

/** Usage-лимит: авто-продолжение его не лечит — фолбэк-моделью сессии
 *  владеет uwuwu-сервер (#2786), самоповтор плагина только дрался бы с ним. */
export const isUsageLimitFailure = (error: LimitFailureError): boolean =>
  classifyLimitFailure(error) === "usage"

interface SessionStateEntry {
  handledAt: number
  consecutive: number
  lastTouchedAt: number
  stopped: boolean
}

interface AutoContinueState {
  readonly sessions: Map<string, SessionStateEntry>
  /** Returns the entry for the session, creating and touching it if needed. */
  touch(sessionID: string): SessionStateEntry
  stop(sessionID: string): void
  rearm(sessionID: string): void
  reset(sessionID: string): void
  sweep(now: number): void
}

export const isTransientFailure = (error: LimitFailureError): boolean =>
  classifyLimitFailure(error) === "concurrency" ||
  (!isUsageLimitFailure(error) &&
    (TRANSIENT_ERROR.test(error.type) ||
      error.status === 408 ||
      (error.status !== undefined && error.status >= 500)))

const createAutoContinueState = (): AutoContinueState => {
  const sessions = new Map<string, SessionStateEntry>()
  const entry = (sessionID: string): SessionStateEntry => {
    const existing = sessions.get(sessionID)
    if (existing !== undefined) {
      existing.lastTouchedAt = Date.now()
      return existing
    }
    const fresh: SessionStateEntry = {
      handledAt: 0,
      consecutive: 0,
      lastTouchedAt: Date.now(),
      stopped: false,
    }
    sessions.set(sessionID, fresh)
    return fresh
  }
  return {
    sessions,
    touch: entry,
    stop(sessionID: string): void {
      const current = entry(sessionID)
      current.stopped = true
      current.consecutive = 0
    },
    rearm(sessionID: string): void {
      entry(sessionID).stopped = false
    },
    reset(sessionID: string): void {
      const current = entry(sessionID)
      current.stopped = false
      current.consecutive = 0
    },
    sweep(now: number): void {
      for (const [sessionID, current] of sessions) {
        if (now - current.lastTouchedAt > AUTO_CONTINUE_STATE_TTL_MS) {
          sessions.delete(sessionID)
        }
      }
    },
  }
}

export default Plugin.define({
  id: "sticky-retry",
  setup: async (ctx) => {
    const globals = globalThis as { [key: symbol]: unknown }

    // RPC port is a per-process singleton exactly like the proxy: several
    // location instances share one registration, and it is never disposed on
    // unload (same lifetime policy as the forwarder). Registration failure
    // is non-fatal: emit stays undefined and the TUI falls back to the log.
    let emit = globals[RPC_GUARD] as Emit | undefined
    if (emit === undefined) {
      try {
        const rpcRegistration = await ctx.rpc.register(RETRY_RPC, {})
        // Undefined fields must be STRIPPED before emit: the server validates
        // the payload against the event schema, and an explicit undefined
        // behind an optional property fails it ("Expected string").
        emit = (rawEvent) => {
          const event = stripUndefined(rawEvent)
          void rpcRegistration.events
            .emit("status", event as unknown as Record<string, unknown>)
            .catch((emitError: unknown) => {
              // a dead TUI must never break a retry — but a dead channel
              // must be visible, or the log-tail fallback hides its need
              log(`rpc emit failed kind=${String(event.kind)}: ${scrubErrorText(emitError)}`)
            })
        }
        globals[RPC_GUARD] = emit
        log("rpc status-events armed")
      } catch (error) {
        log(`rpc registration failed — TUI falls back to log tail (${scrubErrorText(error)})`)
      }
    }
    const emitSupplier: EmitSupplier = () => globals[RPC_GUARD] as Emit | undefined

    let proxy = globals[PROXY_GUARD] as ProxyHandle | null | undefined
    if (proxy === undefined) {
      proxy = startProxy(emitSupplier)
      globals[PROXY_GUARD] = proxy
    }

    const registrations: Array<{ dispose(): Promise<void> }> = []

    const bypass =
      (globals[BYPASS_GUARD] as BypassTracker | undefined) ?? createBypassTracker()
    globals[BYPASS_GUARD] = bypass

    // The hook is registered in EVERY plugin instance (one per location) —
    // session events are only delivered to the matching location. The
    // rewrite itself is idempotent: an already-rewrapped baseURL (this or
    // another instance's) is skipped by the proxy-origin prefix check.
    if (proxy !== null) {
      const proxyOrigin = `http://127.0.0.1:${proxy.port}`
      registrations.push(
        await ctx.session.hook("model.request", (event) => {
          try {
            bypass.note(event.sessionID, event.model.providerID, event.model.id)
            if (isBypassedProvider(event.model.providerID)) return
            const base = event.baseURL
            if (base === undefined || base === "") return
            if (!/^https?:\/\//i.test(base)) return
            if (base.startsWith(`${proxyOrigin}/`)) return
            event.baseURL = `${proxyOrigin}${PATH_PREFIX}${encodeURIComponent(base)}`
            // Threading sessionID for status events; prepareUpstream strips
            // the header before the request reaches the provider.
            event.headers[SESSION_HEADER] = event.sessionID
            log(`rewrite ${event.model.providerID} -> ${originAndPath(base)}`)
          } catch {
            // never break the request over a rewrite failure
          }
        }),
      )
      log(`rewrite armed -> ${proxyOrigin}${PATH_PREFIX}<original>`)
    }

    registrations.push(
      await ctx.session.hook("retry", (event) => {
        try {
          bypass.note(event.sessionID, event.model.providerID)
          if (isBypassedProvider(event.model.providerID)) return
          const limitError = event.error as unknown as LimitFailureError
          if (classifyLimitFailure(limitError) === "usage") {
            // Usage-лимит (#2786) не ретраится: терминальный отказ хода
            // уходит в журнал сессии, сервер переводит её на фолбэк-модель.
            // Concurrency-429 (#2875) сюда не попадает — его ретраит decide
            // ниже по bodyText. Без текста голый 429 консервативно usage.
            log(
              `rate-limit-yield session=${event.sessionID} type=${event.error.type} attempt=${event.attempt}`,
            )
            event.decision = { retry: false }
            return
          }
          const decision = decide({
            status: event.error.status,
            bodyText: limitFailureText(limitError),
            transportError: event.error.status === undefined,
            attempt: event.attempt,
          })
          if (decision.retry) {
            emitOrLog(
              emitSupplier(),
              `fallback-retry attempt=${event.attempt} type=${event.error.type} delay=${Math.round(decision.delayMs / 1000)}s`,
              {
                kind: "fallback-retry",
                sessionID: event.sessionID,
                status: event.error.status,
                transport: event.error.type,
                attempt: event.attempt,
                delayMs: decision.delayMs,
              },
            )
            event.decision = { retry: true, delay: decision.delayMs }
          }
        } catch {
          // never break the retry pipeline over the fallback
        }
      }),
    )

    // Auto-continue: subscribed in every instance because session events
    // are only delivered to the matching location. The global state map
    // dedupes when several instances see the same event. The handler never
    // awaits long: the delayed synthetic prompt is scheduled, so an
    // interrupt arriving during the wait is still honored in the callback.
    const state =
      (globals[AUTO_CONTINUE_GUARD] as AutoContinueState | undefined) ?? createAutoContinueState()
    globals[AUTO_CONTINUE_GUARD] = state
    const subscription = new AbortController()
    void (async () => {
      // The server event stream can break (observed: InterruptError on
      // /api/event when a session runner dies). Resubscribe forever while
      // this plugin instance is loaded, or auto-continue silently dies.
      while (!subscription.signal.aborted) {
        try {
          log("event-subscribe opening")
          for await (const event of ctx.event.subscribe({ signal: subscription.signal })) {
            try {
              scheduleAutoContinue(ctx, state, event as unknown as SessionFailureEvent, subscription.signal, emitSupplier, bypass)
            } catch {
              // one bad event must never break the stream
            }
          }
          log("event-subscribe ended")
        } catch (error) {
          log(`event-subscribe error: ${scrubErrorText(error)}`)
        }
        if (subscription.signal.aborted) return
        await abortableSleep(5_000, subscription.signal).catch(() => {})
      }
    })()

    log(`setup complete (proxy=${proxy === null ? "inert" : `port ${proxy.port}`}, auto-continue=on)`)
    return () => {
      subscription.abort()
      for (const registration of registrations) void registration.dispose()
    }
  },
})

interface SessionFailureEvent {
  readonly type: string
  readonly data?: {
    readonly sessionID?: string
    readonly error?: { readonly type: string; readonly message?: string; readonly status?: number }
  }
}

/** Fast, never-blocking event routing. The only slow part — waiting out the
 *  retry delay before re-prompting — happens inside a timer callback that
 *  re-checks the user-interrupt flag right before sending. */
const scheduleAutoContinue = (
  ctx: Plugin.Context,
  state: AutoContinueState,
  event: SessionFailureEvent,
  subscriptionSignal: AbortSignal,
  emitSupplier: EmitSupplier,
  bypass: BypassTracker,
): void => {
  const sessionID = event.data?.sessionID
  if (sessionID === undefined) return
  if (bypass.has(sessionID)) return
  state.sweep(Date.now())

  if (event.type === "session.execution.interrupted") {
    // No continue-cancelled here: most interrupts have no scheduled
    // continue behind them; a real scheduled one is cancelled (and
    // emitted) by its own timeout callback seeing stopped=true.
    state.stop(sessionID)
    return
  }
  if (event.type === "session.execution.started") {
    // A new execution after an interrupt means the user re-engaged: re-arm
    // auto-continue. The consecutive-failure counter is NOT reset here —
    // our own synthetic continue also fires this event, and the schedule
    // must keep growing across outage cycles.
    state.rearm(sessionID)
    return
  }
  if (event.type === "session.execution.succeeded") {
    state.reset(sessionID)
    return
  }
  if (event.type !== "session.execution.failed") return
  const error = event.data?.error
  if (error === undefined) return
  if (isUsageLimitFailure(error)) {
    log(
      `auto-continue skip session=${sessionID} rate-limit type=${error.type} status=${error.status ?? "-"}`,
    )
    return
  }
  if (!isTransientFailure(error)) {
    log(`auto-continue skip session=${sessionID} non-transient type=${error.type}`)
    return
  }
  const entry = state.touch(sessionID)
  if (entry.stopped) {
    log(`auto-continue skip session=${sessionID} user interrupted`)
    return
  }
  const now = Date.now()
  if (now - entry.handledAt < AUTO_CONTINUE_DEDUPE_MS) return
  if (entry.consecutive >= MAX_AUTO_CONTINUES) {
    log(`auto-continue cap reached session=${sessionID} (${MAX_AUTO_CONTINUES}) — giving up`)
    emitSupplier()?.({
      kind: "continue-capped",
      sessionID,
      attempt: entry.consecutive,
      transport: error.type,
    })
    return
  }
  entry.handledAt = now
  entry.consecutive += 1
  const attempt = entry.consecutive
  const delayMs = scheduleDelayMs(attempt)
  emitOrLog(
    emitSupplier(),
    `auto-continue session=${sessionID} attempt=${attempt} type=${error.type} in=${Math.round(delayMs / 1000)}s`,
    {
      kind: "continue-scheduled",
      sessionID,
      attempt,
      delayMs,
      transport: error.type,
      detail: error.message !== undefined ? scrubDetail(error.message) : undefined,
    },
  )
  setTimeout(() => {
    const fresh = state.sessions.get(sessionID)
    if (subscriptionSignal.aborted) return
    if (fresh === undefined || fresh.stopped) {
      log(`auto-continue cancelled session=${sessionID}`)
      emitSupplier()?.({ kind: "continue-cancelled", sessionID, attempt })
      return
    }
    void ctx.session
      .synthetic({
        sessionID,
        text: `[sticky-retry] provider outage (${error.type}) — auto-continuing, attempt ${attempt}.`,
      })
      .then(() => {
        log(`auto-continue sent session=${sessionID} attempt=${attempt}`)
        emitSupplier()?.({ kind: "continue-sent", sessionID, attempt })
      })
      .catch((syntheticError: unknown) => {
        log(`auto-continue failed session=${sessionID}: ${scrubErrorText(syntheticError)}`)
        emitSupplier()?.({
          kind: "continue-failed",
          sessionID,
          attempt,
          transport: scrubDetail(String(syntheticError)),
        })
      })
  }, delayMs)
}

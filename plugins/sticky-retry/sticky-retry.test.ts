import { describe, expect, test } from "bun:test"
import {
  RETRY_AFTER_BUFFER_MS,
  RETRY_AFTER_CAP_MS,
  SCHEDULE_MS,
  abortableSleep,
  buildUpstreamUrl,
  decide,
  isRateLimitStatus,
  isRetryableStatus,
  isTransientFailure,
  parseRetryAfterMs,
  relayResponse,
  scheduleDelayMs,
  scrubErrorText,
} from "./index.ts"

describe("scheduleDelayMs", () => {
  test("follows the 1,2,3,5,7,10,15 minute schedule then stays at 15 minutes", () => {
    const expectedMinutes = [1, 2, 3, 5, 7, 10, 15]
    expectedMinutes.forEach((minutes, index) => {
      expect(scheduleDelayMs(index + 1)).toBe(minutes * 60_000)
    })
    expect(scheduleDelayMs(8)).toBe(900_000)
    expect(scheduleDelayMs(100)).toBe(900_000)
  })

  test("clamps non-positive attempts to the first schedule entry", () => {
    expect(scheduleDelayMs(0)).toBe(SCHEDULE_MS[0])
  })
})

describe("parseRetryAfterMs", () => {
  test("parses delay-seconds", () => {
    expect(parseRetryAfterMs("3")).toBe(3_000)
    expect(parseRetryAfterMs("0")).toBe(0)
  })

  test("parses an HTTP-date into a delta from now", () => {
    const now = Date.parse("2026-09-12T00:00:00Z")
    expect(parseRetryAfterMs("Mon, 12 Sep 2026 00:01:30 GMT", now)).toBe(90_000)
  })

  test("a past HTTP-date clamps to zero", () => {
    const now = Date.parse("2026-09-12T00:00:00Z")
    expect(parseRetryAfterMs("Mon, 11 Sep 2026 00:00:00 GMT", now)).toBe(0)
  })

  test("returns undefined for missing or unparseable values", () => {
    expect(parseRetryAfterMs(null)).toBeUndefined()
    expect(parseRetryAfterMs("")).toBeUndefined()
    expect(parseRetryAfterMs("soon")).toBeUndefined()
    expect(parseRetryAfterMs("  ")).toBeUndefined()
  })
})

describe("isRetryableStatus", () => {
  test("retries 408 and all 5xx, but not 429 (server owns fallback, #2786)", () => {
    expect(isRetryableStatus(408)).toBeTrue()
    expect(isRetryableStatus(429)).toBeFalse()
    expect(isRateLimitStatus(429)).toBeTrue()
    for (let status = 500; status < 600; status += 1) {
      expect(isRetryableStatus(status)).toBeTrue()
    }
  })

  test("passes through success, redirects and deterministic client errors", () => {
    for (const status of [200, 201, 204, 302, 400, 401, 403, 404, 409, 422, 429]) {
      expect(isRetryableStatus(status)).toBeFalse()
    }
  })
})

describe("decide", () => {
  test("transport errors always retry on the schedule", () => {
    const result = decide({ transportError: true, attempt: 2 })
    expect(result.retry).toBeTrue()
    expect(result.delayMs).toBe(120_000)
  })

  test("retryable statuses without Retry-After use the schedule", () => {
    const result = decide({ status: 503, attempt: 3 })
    expect(result).toEqual({ retry: true, delayMs: 180_000 })
  })

  test("429 is yielded without retry (#2786)", () => {
    expect(decide({ status: 429, attempt: 1 })).toEqual({ retry: false, delayMs: 0 })
  })

  test("429 concurrency body retries, usage body yields (#2875)", () => {
    expect(
      decide({
        status: 429,
        attempt: 1,
        bodyText: '{"error":{"code":"1302","message":"Rate limit reached for requests"}}',
      }).retry,
    ).toBeTrue()
    expect(
      decide({
        status: 429,
        attempt: 1,
        bodyText: '{"error":{"code":"1308","message":"Usage limit reached for 5 hour"}}',
      }),
    ).toEqual({ retry: false, delayMs: 0 })
    expect(
      decide({ status: 429, attempt: 1, bodyText: "Rate limit exceeded. Please try again later." })
        .retry,
    ).toBeTrue()
  })

  test("a Retry-After smaller than the schedule loses to the schedule", () => {
    expect(decide({ status: 503, attempt: 4, retryAfterMs: 2_000 })).toEqual({
      retry: true,
      delayMs: 300_000,
    })
  })

  test("a larger Retry-After wins with the buffer added", () => {
    expect(decide({ status: 503, attempt: 1, retryAfterMs: 120_000 })).toEqual({
      retry: true,
      delayMs: 120_000 + RETRY_AFTER_BUFFER_MS,
    })
  })

  test("an oversized Retry-After is capped", () => {
    expect(decide({ status: 503, attempt: 1, retryAfterMs: RETRY_AFTER_CAP_MS * 10 })).toEqual({
      retry: true,
      delayMs: RETRY_AFTER_CAP_MS,
    })
  })

  test("non-retryable statuses pass through without delay", () => {
    for (const status of [200, 302, 400, 401, 404, 429]) {
      expect(decide({ status, attempt: 1 })).toEqual({ retry: false, delayMs: 0 })
    }
  })
})

describe("isTransientFailure", () => {
  test("transport, timeout, stream and truncation error types are transient", () => {
    for (const type of [
      "provider.transport",
      "provider.timeout",
      "provider.overloaded",
      "provider.invalid-output",
      "stream error: INTERNAL_ERROR",
      "network unreachable",
      "fetch failed",
    ]) {
      expect(isTransientFailure({ type })).toBeTrue()
    }
  })

  test("usage failures are never auto-continued; concurrency is transient (#2875)", () => {
    expect(isTransientFailure({ type: "provider.quota", status: 429 })).toBeFalse()
    expect(isTransientFailure({ type: "Usage limit reached" })).toBeFalse()
    expect(isTransientFailure({ type: "unknown", status: 429 })).toBeFalse()
    expect(isTransientFailure({ type: "provider.rate-limit", status: 429 })).toBeTrue()
    expect(isTransientFailure({ type: "provider.rate-limit" })).toBeTrue()
    expect(isTransientFailure({ type: "rate_limit_error" })).toBeTrue()
  })

  test("deterministic request errors are not transient", () => {
    for (const type of ["provider.invalid-request", "aborted", "compaction.failed"]) {
      expect(isTransientFailure({ type })).toBeFalse()
    }
    expect(isTransientFailure({ type: "provider.invalid-request", status: 404 })).toBeFalse()
    expect(isTransientFailure({ type: "provider.api", status: 401 })).toBeFalse()
  })

  test("transient HTTP statuses qualify regardless of the type string", () => {
    expect(isTransientFailure({ type: "unknown", status: 408 })).toBeTrue()
    expect(isTransientFailure({ type: "unknown", status: 503 })).toBeTrue()
  })
})

describe("abortableSleep", () => {
  test("resolves after the delay when the signal stays live", async () => {
    const controller = new AbortController()
    const startedAt = Date.now()
    await abortableSleep(50, controller.signal)
    expect(Date.now() - startedAt).toBeGreaterThanOrEqual(45)
  })

  test("rejects immediately when the signal is already aborted", async () => {
    const controller = new AbortController()
    controller.abort()
    expect(abortableSleep(60_000, controller.signal)).rejects.toThrow()
  })

  test("rejects mid-wait when the signal aborts", async () => {
    const controller = new AbortController()
    const pending = abortableSleep(60_000, controller.signal)
    setTimeout(() => controller.abort(), 30)
    await expect(pending).rejects.toThrow()
  })
})

describe("scrubErrorText", () => {
  test("replaces URLs (which may carry query secrets) and truncates", () => {
    const scrubbed = scrubErrorText('fetch failed for https://api.example.com/v1?key=SECRET')
    expect(scrubbed).not.toContain("SECRET")
    expect(scrubbed).toContain("[url]")
    expect(scrubbed.length).toBeLessThanOrEqual(160)
  })
})

describe("relayResponse", () => {
  test("drops content-encoding and content-length from the relayed headers", () => {
    const upstream = new Response("plain body", {
      status: 429,
      headers: {
        "content-type": "application/json",
        "content-encoding": "gzip",
        "content-length": "99",
        "retry-after": "3",
      },
    })
    const relayed = relayResponse(upstream)
    expect(relayed.status).toBe(429)
    expect(relayed.headers.get("content-type")).toBe("application/json")
    expect(relayed.headers.get("content-encoding")).toBeNull()
    expect(relayed.headers.get("content-length")).toBeNull()
    expect(relayed.headers.get("retry-after")).toBe("3")
  })
})

describe("buildUpstreamUrl", () => {
  test("concatenates base without trailing slash and appended path", () => {
    expect(buildUpstreamUrl("https://api.example.com/v1", "/chat/completions")).toBe(
      "https://api.example.com/v1/chat/completions",
    )
  })

  test("avoids a duplicate slash when the base ends with a slash", () => {
    expect(buildUpstreamUrl("https://api.example.com/v1/", "/chat/completions")).toBe(
      "https://api.example.com/v1/chat/completions",
    )
  })

  test("preserves nested base paths", () => {
    expect(buildUpstreamUrl("https://z.example/api/coding/paas/v4", "/chat/completions")).toBe(
      "https://z.example/api/coding/paas/v4/chat/completions",
    )
  })

  test("keeps the query string appended by the provider SDK", () => {
    expect(buildUpstreamUrl("https://api.example.com/v1", "/chat/completions?key=abc")).toBe(
      "https://api.example.com/v1/chat/completions?key=abc",
    )
  })

  test("returns the bare base when nothing was appended", () => {
    expect(buildUpstreamUrl("https://api.example.com/v1", "")).toBe("https://api.example.com/v1")
  })
})

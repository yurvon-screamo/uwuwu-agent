// Контракт sticky-retry → UI: scrub, разбор тел ошибок провайдеров,
// форматтеры футера/тостов. Чистые функции — без сети и без плагин-рантайма.
import { describe, expect, test } from "bun:test"
import {
  DETAIL_MAX_CHARS,
  extractErrorDetail,
  formatRetryLine,
  scrubDetail,
  toastVariant,
  type RetryStatusEvent,
} from "./contract.ts"

describe("scrubDetail", () => {
  test("URL -> [url]", () => {
    expect(scrubDetail("fail at https://api.example.com/v1?key=secret here")).toBe(
      "fail at [url] here",
    )
  })
  test("Bearer/Basic -> [redacted]", () => {
    expect(scrubDetail("auth failure: Bearer abc123.def456_ghi")).toBe(
      "auth failure: Bearer [redacted]",
    )
    expect(scrubDetail("proxy: Basic dXNlcjpwYXNzd29yZA==")).toBe("proxy: Basic [redacted]")
  })
  test("AIza- и sk-ключи -> [redacted]", () => {
    expect(scrubDetail("key AIzaSyA1234567890abcdefghijklmnopqrstuv rejected")).toBe(
      "key [redacted] rejected",
    )
    expect(scrubDetail("bad key sk-proj123456789 expired")).toBe("bad key [redacted] expired")
    expect(scrubDetail("anthropic key sk-ant-api03-abcdef123456ghi rejected")).toBe(
      "anthropic key [redacted] rejected",
    )
  })
  test("заголовки x-api-key/api-key/cookie -> [redacted]", () => {
    expect(scrubDetail("echo x-api-key: supersecret123")).toBe("echo x-api-key: [redacted]")
    expect(scrubDetail("echo API-KEY = supersecret123")).toBe("echo API-KEY: [redacted]")
    expect(scrubDetail("echo cookie: session=abc")).toBe("echo cookie: [redacted]")
  })
  test("JSON-поля apiKey/token -> [redacted]", () => {
    expect(scrubDetail('{"apiKey":"verysecret","note":"ok"}')).toBe(
      '{"apiKey":"[redacted]","note":"ok"}',
    )
    expect(scrubDetail('{"access_token":"abc.def","x":1}')).toBe(
      '{"access_token":"[redacted]","x":1}',
    )
  })
  test("cap 400 символов", () => {
    expect(scrubDetail("x".repeat(1000)).length).toBe(DETAIL_MAX_CHARS)
  })
})

describe("extractErrorDetail", () => {
  test("форма OpenAI: error.message + код", () => {
    const body = JSON.stringify({
      error: { message: "Rate limit exceeded", code: "429" },
    })
    expect(extractErrorDetail(body)).toBe("429: Rate limit exceeded")
  })
  test("форма Anthropic: type=error, error.type+message", () => {
    const body = JSON.stringify({
      type: "error",
      error: { type: "overloaded_error", message: "Overloaded" },
    })
    expect(extractErrorDetail(body)).toBe("Overloaded")
  })
  test("форма Gemini: error.code+message+status", () => {
    const body = JSON.stringify({
      error: { code: 503, message: "Service unavailable", status: "UNAVAILABLE" },
    })
    expect(extractErrorDetail(body)).toBe("503: Service unavailable")
  })
  test("пустой error.message проваливается на корневой message", () => {
    const body = JSON.stringify({ error: { code: "x" }, message: "fallback" })
    expect(extractErrorDetail(body)).toBe("fallback")
  })
  test("плоский message без error", () => {
    expect(extractErrorDetail(JSON.stringify({ message: "quota exhausted" }))).toBe(
      "quota exhausted",
    )
  })
  test("не-JSON -> плоский текст, scrub применяется", () => {
    expect(extractErrorDetail("boom at https://upstream/x")).toBe("boom at [url]")
  })
  test("пустое тело -> пустая строка", () => {
    expect(extractErrorDetail("")).toBe("")
    expect(extractErrorDetail("   \n")).toBe("")
  })
  test("секреты в сообщении маскируются", () => {
    const body = JSON.stringify({
      error: { message: "key Bearer sk-live1234567890ab is invalid" },
    })
    expect(extractErrorDetail(body)).toBe("key Bearer [redacted] is invalid")
  })
})

describe("formatRetryLine", () => {
  test("retry: статус, попытка, задержка, причина", () => {
    const event: RetryStatusEvent = {
      kind: "retry",
      status: 429,
      attempt: 3,
      delayMs: 420_000,
      detail: "rate limited",
    }
    expect(formatRetryLine(event)).toBe("⟳ HTTP 429 attempt 3 · next in 7m · rate limited")
  })
  test("транспортная причина без статуса", () => {
    const event: RetryStatusEvent = {
      kind: "retry",
      transport: "ECONNRESET",
      attempt: 2,
      delayMs: 120_000,
    }
    expect(formatRetryLine(event)).toBe("⟳ HTTP ? attempt 2 · next in 2m · ECONNRESET")
  })
  test("recovered / give-up", () => {
    expect(formatRetryLine({ kind: "recovered", status: 200, attempt: 4 })).toBe(
      "✓ recovered attempt 4",
    )
    expect(formatRetryLine({ kind: "give-up", transport: "stream lifetime cap" })).toBe(
      "✗ gave up · stream lifetime cap",
    )
  })
  test("auto-continue виды", () => {
    expect(
      formatRetryLine({ kind: "continue-scheduled", attempt: 1, delayMs: 60_000 }),
    ).toBe("⟳ auto-continue attempt 1 · next in 1m")
    expect(formatRetryLine({ kind: "continue-capped", attempt: 50 })).toBe(
      "✗ auto-continue cap reached attempt 50",
    )
  })
})

describe("toastVariant", () => {
  test("предупреждение/успех/ошибка/инфо по виду события", () => {
    expect(toastVariant("retry")).toBe("warning")
    expect(toastVariant("fallback-retry")).toBe("warning")
    expect(toastVariant("recovered")).toBe("success")
    expect(toastVariant("give-up")).toBe("error")
    expect(toastVariant("continue-capped")).toBe("error")
    expect(toastVariant("continue-failed")).toBe("error")
    expect(toastVariant("continue-scheduled")).toBe("info")
    expect(toastVariant("continue-cancelled")).toBe("info")
    expect(toastVariant("continue-sent")).toBe("success")
  })
})

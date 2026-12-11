// Общий тест-хелпер изоляции живого журнала sticky-retry (uwuwu#2223):
// тесты перехватывают запись через те же symbol-синглтоны, что использует
// плагин, и восстанавливают их — прод-лог в тестах не пишется.
import { createBypassTracker, type BypassTracker } from "./index.ts"

const LOG_SINK = Symbol.for("sticky-retry.log-sink")
const BYPASS_GUARD = Symbol.for("sticky-retry.bypass")

export const isolateLogs = async <T>(
  run: (lines: string[], bypass: BypassTracker) => Promise<T>,
): Promise<T> => {
  const globals = globalThis as { [key: symbol]: unknown }
  const previousLog = globals[LOG_SINK]
  const previousBypass = globals[BYPASS_GUARD]
  const lines: string[] = []
  globals[LOG_SINK] = (line: string) => { lines.push(line) }
  globals[BYPASS_GUARD] = createBypassTracker()
  try {
    const result = await run(lines, globals[BYPASS_GUARD] as BypassTracker)
    // Страховочный дренаж: основную гарантию дают тесты, дожидаясь внутри
    // run фактической строки закрытия в коллекторе (ws-tunnel upstream
    // closed, event-subscribe ended); этот сон только подхватывает хвост,
    // не имевший наблюдаемого сигнала.
    await Bun.sleep(50)
    return result
  } finally {
    if (previousLog === undefined) delete globals[LOG_SINK]
    else globals[LOG_SINK] = previousLog
    if (previousBypass === undefined) delete globals[BYPASS_GUARD]
    else globals[BYPASS_GUARD] = previousBypass
  }
}

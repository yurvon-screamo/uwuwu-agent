//! Гейты сталл-прохода: компакция и лимит; здесь же контракт результата
//! и пороги контура (тела перенесены без правок, #1864).

use super::tick::{BoardPlan, TickOutcome, TickUseCase};
use crate::ports::QuotaProbe;
use std::sync::Arc;
use uwuwu_domain::Task;

/// Сталл-детект: stage-сессия жива, но ход завершён (тишина) и статус
/// не переведён — строка висит до внешнего толчка (паттерн 16.11:
/// #1151, #1135, #384 — агент заканчивает ход без статусной транзакции).
/// Автопинг через час молчания, повтор через два, затем Needs attention.
pub const STALL_SILENCE_MS: u64 = 60 * 60_000;
pub const STALL_PING_EVERY_MS: u64 = 2 * 60 * 60_000;
pub const STALL_MAX_PINGS: u32 = 2;
/// Мягкий пинг (санкция владельца 16.11): ход завершён (idle), транзакция
/// не закрыта — прямой промпт в сессию через 15 мин, повтор через 30.
pub const STALL_SOFT_SILENCE_MS: u64 = 15 * 60_000;
pub const STALL_SOFT_EVERY_MS: u64 = 30 * 60_000;
/// Горизонт подавления сталл-детекта живым фоновым джобом (#1823,
/// слово владельца 02.12.2026 «1 час»): running-джоб моложе горизонта —
/// живая сессия, пинги/эскалация не выполняются; старше —
/// прежняя механика (страховка потерянного хода ADR-044).
pub const STALL_JOB_HORIZON_MS: u64 = 60 * 60_000;

/// Результат прохода сталл-детекта по строке.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StallAct {
    None,
    Pinged,
    /// Мягкий пинг: ход завершён (idle), прямой промпт в сессию.
    SoftPinged,
    /// Мягкий пинг отложен CUP-капом (#1313): пинг — запуск хода, слот
    /// не выдан, mark не пишется — доставка ретраится следующим тиком.
    Deferred,
    Flagged,
    /// Недостоверная проба исполнителя: сталл-проход строки отложен —
    /// вердикт о тишине не может быть получен (#1281, срез честности
    /// пробы). Эскалация и запись каунтеров не выполняются.
    ProbeFailed,
    /// Лимитная тишина (#1477): окно подписки исчерпано (проба квоты) —
    /// простой классифицирован как лимитный: пинги/каунтеры/
    /// эскалация не выполняются, самовозобновление — пробой после спада.
    LimitPaused,
    /// Компакция-тишина (#1857): свежайшая запись журнала — running-
    /// компакция, ходы сессии блокированы нативным compact. Класс не
    /// сталл: пинги/парковка не применяются, сигнал отдельным
    /// контуром; самовозобновление — завершением компакции.
    CompactionRunning,
}

/// Полоса отказов пробы за тик, при которой тик сигнализирует деградацию
/// пробы одним громким событием (прецедент ограниченной деградации
/// ADR-086); обработка остальных строк не останавливается — изоляция
/// построчная (#1281).
impl TickUseCase {
    /// Компакция-гейт (#1857): проба маркера незавершённой компакции.
    /// Some — тишина классифицирована компакцией (CompactionRunning,
    /// сталл-механика не применяется) или проба недостоверна
    /// (ProbeFailed, #1281); None — маркера нет, старая механика.
    pub(crate) async fn compaction_gate(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        now: u64,
        out: &mut TickOutcome,
    ) -> Option<StallAct> {
        match self
            .sessions
            .project(&board.project)
            .compaction_running_ms(session)
            .await
        {
            Ok(Some(started_ms)) => {
                // пауза — норма контура: info, как stall.limit_paused;
                // атрибуты — значениями, не Debug
                tracing::info!(
                    event = "stall.compaction_running",
                    number = task.number(),
                    compaction_min = now.saturating_sub(started_ms) / 60_000,
                    "Тишина — незавершённая компакция: сталл-механика не \
                     применяется, ходы сессии ждут завершения compact"
                );
                out.compaction_running += 1;
                Some(StallAct::CompactionRunning)
            }
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(
                    event = "stall.compaction_probe_err",
                    number = task.number(),
                    error = %e,
                    "Проба маркера компакции недостоверна — сталл-проход \
                     строки отложен"
                );
                Some(StallAct::ProbeFailed)
            }
        }
    }

    /// Лимитный гейт (#1477): исчерпание окна подписки — простой ходов
    /// нормативный, не сбой сессии. Каунтеры раунда не пишутся
    /// (пост-резетный пинг не задерживается). Err пробы — None: старая
    /// механика немедленно, отказ пробы не парализует эскалацию
    /// сталл-детекта (проба — улучшение, не зависимость).
    pub(crate) async fn quota_gate(
        &self,
        quota: &Arc<dyn QuotaProbe>,
        task: &Task,
        out: &mut TickOutcome,
    ) -> Option<StallAct> {
        match quota.probe().await {
            Ok(snapshot) if snapshot.exhausted => {
                // пауза — норма контура (#1477): info, как stall.soft_pinged,
                // а не уровень эскалации; атрибуты — значениями, не Debug
                tracing::info!(
                    event = "stall.limit_paused",
                    number = task.number(),
                    window_pct = snapshot
                        .window_pct
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "none".into()),
                    reset_at_ms = snapshot
                        .reset_at_ms
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "none".into()),
                    "Лимитная тишина: окно подписки исчерпано — строка на паузе \
                     без эскалации, продолжит после спада процента"
                );
                out.limit_paused += 1;
                Some(StallAct::LimitPaused)
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(
                    event = "stall.quota_probe_err",
                    number = task.number(),
                    error = %e,
                    "Проба квоты недоступна — лимитный гейт пропущен, \
                     сталл-механика живёт как раньше"
                );
                None
            }
        }
    }
}

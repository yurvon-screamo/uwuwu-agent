//! Гейты сталл-прохода: компакция и лимит; здесь же контракт результата
//! и пороги контура.

use super::tick::{BoardPlan, TickOutcome, TickUseCase};
use crate::ports::QuotaProbe;
use std::sync::Arc;
use uwuwu_domain::{Slot, Task};

// Сталл-детект: stage-сессия жива, но ход завершён (тишина) и статус
// не переведён — строка висит до внешнего толчка (паттерн 16.11).
// Пороги и интервалы пингов читаются из `[pipeline]` (uwuwu#1798).
// Горизонт подавления сталл-детекта живым фоновым джобом (#1823,
// слово владельца 02.12.2026 «1 час») читается из `[pipeline]`
// через runtime_values::stall_job_horizon_ms (uwuwu#1798).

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
    /// Мёртвый/транзиентно отказавший ход возвращён в стадию (#2793):
    /// коммент-причина опубликован, раунд сталла сброшен; wakeup
    /// следующего тика доставит его в ту же мастер-сессию.
    TurnReturned,
    /// Лимитная тишина (#1477): окно подписки исчерпано (проба квоты) —
    /// простой классифицирован как лимитный: пинги/каунтеры/
    /// эскалация не выполняются, самовозобновление — пробой после спада.
    LimitPaused,
    /// Компакция-тишина (#1857): свежайшая запись журнала — running-
    /// компакция, ходы сессии блокированы нативным compact. Класс не
    /// сталл: пинги/парковка не применяются, сигнал отдельным
    /// контуром; самовозобновление — завершением компакции.
    CompactionRunning,
    /// Ожидание ответа на вопрос роли (#2007): держатель спросил другого
    /// агента и завершил ход — это не тишина. Подавление до доставки
    /// обратной ноги (ответ/исход) или терминального исхода.
    QuestionPending,
}

/// Граница автоматических возвратов мёртвого хода (#2793): обработанная
/// смерть (`death_created_ms` пробы), число доставок в эпизоде и вход
/// в статус эпизода (`status_entry_ms` носителя): цикл статусов через
/// тот же статус даёт новый вход — эпизод обнулён. Ключ карты на
/// `TickUseCase` — (доска, номер, slot_key, status_name).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnReturnRecord {
    pub handled_death_created_ms: Option<u64>,
    pub count: u32,
    pub episode_entry_ms: u64,
}

/// Ключ границы эпизода (#2793): (доска, номер, slot_key, status_name).
pub type TurnBoundKey = (String, u64, String, String);

/// Решение шага границы на эскалации (#2793): ключ эпизода, доставки
/// для подписи парковки при исчерпанной границе, номер следующей
/// разрешённой доставки и вход в статус эпизода.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnBoundDecision {
    pub key: TurnBoundKey,
    pub bound_deliveries: Option<u32>,
    pub next_delivery: Option<u32>,
    pub episode_entry_ms: u64,
}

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
        slot: Slot,
        task: &Task,
        out: &mut TickOutcome,
    ) -> Option<StallAct> {
        // Срез F (#2271, #2244): гейт применяется только к провайдеру
        // модели этапа строки. Чужой провайдер пробу даже не вызывает —
        // инцидент: 34 тика stall.limit_paused строки на opencode-go по
        // исчерпанной zai-квоте. Пустой провайдер пробы (не привязана) —
        // прежняя механика.
        let bound = quota.provider();
        if !bound.is_empty() {
            let spawn = self.stage_model(slot, task);
            let stage_provider = spawn.model.provider();
            if bound != stage_provider {
                tracing::debug!(
                    event = "stall.quota_other_provider",
                    number = task.number(),
                    quota_provider = %bound,
                    stage_provider = %stage_provider,
                    "Лимитный гейт пропущен: квота другого провайдера"
                );
                return None;
            }
        }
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

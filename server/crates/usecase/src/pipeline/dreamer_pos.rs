//! Позиция контента посессионного дрима (uwuwu#2961): время последнего
//! события журнала сессии, а не `time.updated` карточки — карточку двигает
//! `POST /api/rpc/experimental.browser/attach` (клиент UI) без сообщений,
//! и прежняя метка `UpTo(updated_ms)` перезаряжала дримера с пустой дельтой.

use super::dreamer::DreamerUseCase;
use crate::ports::SessionInfo;

/// Запас на шум хвоста: карточка пишется раньше финального `idle`-сообщения,
/// хвост бывает новее карточки на секунды (замер `opencode.db`, 24.12.2026:
/// максимум 5523 мс за 7 суток). Новые сообщения отстоят от метки минимум
/// на idle-окно, поэтому запас в 10 секунд для revival ничего не стоит.
pub(super) const CONTENT_SLACK_MS: u64 = 10_000;

impl DreamerUseCase {
    /// Позиция контента: ms последнего события хвоста журнала. Хвост
    /// недоступен или пуст — карточка с warn на отказ (проба улучшение,
    /// а не зависимость: поведение прежнее, отказ не маскируется).
    pub(super) async fn content_pos(&self, s: &SessionInfo) -> u64 {
        match self.sessions.last_activity_any(&s.id).await {
            Ok(Some(ms)) => ms,
            Ok(None) => s.updated_ms,
            Err(e) => {
                tracing::warn!(
                    event = "dreamer.activity_probe_failed",
                    target = %s.id,
                    error = %e,
                    "Проба хвоста журнала недоступна — позиция по карточке сессии"
                );
                s.updated_ms
            }
        }
    }

    /// Источник дополнился после позиции `pos` прошлого прогона.
    /// Карточка не новее метки — новых событий нет, GET не нужен; новее —
    /// решает хвост журнала с запасом `CONTENT_SLACK_MS`.
    pub(super) async fn revived(&self, s: &SessionInfo, pos: u64) -> bool {
        s.updated_ms > pos && self.content_pos(s).await > pos.saturating_add(CONTENT_SLACK_MS)
    }
}

impl DreamerUseCase {
    /// Кандидат тика (#2961): синхронные фильтры `is_fresh_candidate`
    /// (для `UpTo` — предфильтр «карточка новее метки»), затем `revived` —
    /// первой из асинхронных проб: один GET хвоста отсекает attach-сдвиг
    /// карточки, прочие пробы уходят только подтвердившемуся кандидату.
    pub(super) async fn eligible(&self, s: &SessionInfo, now: u64) -> bool {
        self.is_fresh_candidate(s, now) && self.revived_after_mark(s).await
    }

    /// Метка после рана — позиция контента, не ниже карточки: верхний
    /// предел и для attach после рана, и для отстающей карточки.
    pub(super) async fn content_mark(&self, s: &SessionInfo) -> crate::ports::DreamerMark {
        crate::ports::DreamerMark::UpTo(self.content_pos(s).await.max(s.updated_ms))
    }

    /// Возобновление по метке тика: без метки — кандидат без пробы
    /// (первый прогон), `Forever` отсеян синхронно, `UpTo` — `revived`.
    pub(super) async fn revived_after_mark(&self, s: &SessionInfo) -> bool {
        match self.state.dreamer_mark(&s.id) {
            Some(crate::ports::DreamerMark::UpTo(pos)) => self.revived(s, pos).await,
            _ => true,
        }
    }
}

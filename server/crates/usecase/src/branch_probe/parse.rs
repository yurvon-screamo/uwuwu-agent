//! Чистый кусок пробы доставки (#2610): условие self-reap.
//! Вынесен из branch_probe.rs под лимит размера. Парсинга
//! грамматики скрипта здесь больше нет (#2708): цепочка пробы —
//! примитивные команды, вердикт собирается в sequence.rs.

use crate::ports::SessionInfo;

/// Условие self-reap (#2610): точный титул пробы этой доски, сессия
/// не busy и старше порога по `updated_ms`.
pub(super) fn reapable(s: &SessionInfo, title: &str, now_ms: u64, stale_after_ms: u64) -> bool {
    s.title == title && !s.busy && now_ms.saturating_sub(s.updated_ms) > stale_after_ms
}

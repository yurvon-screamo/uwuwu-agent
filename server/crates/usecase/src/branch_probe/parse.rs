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

/// Базовый URL репозитория из PR-ячейки строки (третья попытка
/// пробы, #2708): GitLab `…/-/merge_requests/<n>`, GitHub/Forgejo
/// `…/pulls/<n>` и `…/pull/<n>` отрезаются до базы. Символы —
/// только shell-безопасное множество примитивной цепочки;
/// всё прочее — None (remote-попытка пропускается).
pub(super) fn repo_url_from_pr(pr: &str) -> Option<String> {
    let pr = pr.trim().trim_end_matches('/');
    if !(pr.starts_with("https://") || pr.starts_with("http://")) {
        return None;
    }
    let base: &str = pr
        .split_once("/-/")
        .map(|(head, _)| head)
        .or_else(|| pr.rfind("/merge_requests/").map(|pos| &pr[..pos]))
        .or_else(|| pr.rfind("/pulls/").map(|pos| &pr[..pos]))
        .or_else(|| pr.rfind("/pull/").map(|pos| &pr[..pos]))?;
    let safe = !base.is_empty()
        && base.chars().all(|c| {
            c.is_alphanumeric()
                || matches!(c, ':' | '/' | '.' | '_' | '-' | '+' | '#' | '@' | '~' | '%')
        });
    safe.then(|| base.to_string())
}

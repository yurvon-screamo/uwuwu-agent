//! Детект границы дева: approve плана на входе в реализацию (#1993).
//! Отложенный вердикт #1837 не несёт стадию, поэтому для паузы нужны
//! дополнительные признаки. Недостоверная проба не даёт хода.

use super::tick::{RowView, TickUseCase};
use crate::ports::CommentRef;
use uwuwu_domain::{ReviewVerdict, Slot, Status};

impl TickUseCase {
    /// Синхронизация записи на входе в переход строки. Возвращает готовый
    /// признак для хелпера перехода — детект не считается дважды.
    pub(super) async fn sync_dev_boundary(&self, view: &RowView<'_>, prev: Option<Status>) -> bool {
        let boundary = self.is_plan_approve(view, prev).await;
        if !boundary {
            self.state
                .set_dev_boundary(&view.board.board, view.task_ref.number(), None);
        }
        boundary
    }

    /// Approve плана ведёт в ту же сессию дева с компакцией. Соседняя пара
    /// статусов — основной путь. Для отложенного вердикта признак стадии
    /// ищется в активности ревьюверов: сессия, опубликовавшая вердикт, заканчивает
    /// ход позже комментария — активность не раньше вердикта. Граница ставится,
    /// когда это сессия план-ревьювера; код-ревью сохраняет историю реализации.
    async fn is_plan_approve(&self, view: &RowView<'_>, prev: Option<Status>) -> bool {
        let task = view.task_ref;
        if task.status() != Status::InProgress {
            return false;
        }
        if prev == Some(Status::ReviewPlan) {
            return true;
        }
        if matches!(
            prev,
            Some(Status::ReviewResult) | Some(Status::ReviewTesting) | Some(Status::Testing)
        ) || self.state.review_verdict(&view.board.board, task.number())
            != Some(ReviewVerdict::Approve)
        {
            return false;
        }
        let Ok(comments) = self.board.latest_comments(task.number()).await else {
            return false;
        };
        // Время вердикта — последний НЕадресованный коммент (#2007): Q&A
        // роли сдвигал бы границу дева (класс #1993).
        let Some(verdict_ms) = verdict_ms_ignoring_addressed(&comments, &|id| {
            self.state
                .addressed_comment(&view.board.board, task.number(), id)
        }) else {
            return false;
        };
        let gateway = self.sessions.project(&view.board.project);
        if let Some(session) = task.session_of(Slot::ResultReview) {
            match gateway.last_activity_ms(session).await {
                Ok(Some(activity)) if activity > verdict_ms => return false,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        match task.session_of(Slot::PlanReview) {
            Some(session) => matches!(
                gateway.last_activity_ms(session).await,
                Ok(Some(activity)) if activity >= verdict_ms
            ),
            None => false,
        }
    }
}

/// Время вердикта: последний коммент карточки, не адресованный роли
/// (#2007) — Q&A сдвигал бы границу дева (класс #1993).
pub(crate) fn verdict_ms_ignoring_addressed(
    comments: &[CommentRef],
    addressed: &dyn Fn(&str) -> bool,
) -> Option<u64> {
    comments
        .iter()
        .rev()
        .find(|comment| !addressed(&comment.id))
        .map(|comment| comment.created_ms)
}

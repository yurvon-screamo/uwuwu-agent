//! Детект границы дева: approve плана на входе в реализацию (#1993).
//! Отложенный вердикт #1837 не несёт стадию, поэтому для паузы нужны
//! дополнительные признаки. Недостоверная проба не даёт хода.

use super::tick::{BoardPlan, RowView, TickUseCase};
use crate::ports::{TaskBoardRepo, TickStateStore};
use crate::router::SessionRouter;
use uwuwu_domain::{ReviewVerdict, Slot, Status, Task};

impl TickUseCase {
    /// Синхронизация записи на входе в переход строки. Возвращает готовый
    /// признак для хелпера перехода — детект не считается дважды.
    pub(super) async fn sync_dev_boundary(&self, view: &RowView<'_>, prev: Option<Status>) -> bool {
        let boundary = is_plan_approve(
            self.board.as_ref(),
            self.state.as_ref(),
            &self.sessions,
            view.board,
            view.task_ref,
            prev,
        )
        .await;
        if !boundary {
            self.state
                .set_dev_boundary(&view.board.board, view.task_ref.number(), None);
        }
        boundary
    }
}

/// Approve плана ведёт в ту же сессию дева с компакцией. Соседняя пара
/// статусов — основной путь. Для отложенного вердикта признак стадии
/// ищется в активности ревьюверов: план-ревью моложе вердикта — граница,
/// код-ревью старше — история реализации остаётся нетронутой.
pub(super) async fn is_plan_approve(
    board: &dyn TaskBoardRepo,
    state: &dyn TickStateStore,
    sessions: &SessionRouter,
    plan: &BoardPlan,
    task: &Task,
    prev: Option<Status>,
) -> bool {
    if task.status() != Status::InProgress {
        return false;
    }
    if prev == Some(Status::ReviewPlan) {
        return true;
    }
    if matches!(
        prev,
        Some(Status::ReviewResult) | Some(Status::ReviewTesting) | Some(Status::Testing)
    ) || state.review_verdict(&plan.board, task.number()) != Some(ReviewVerdict::Approve)
    {
        return false;
    }
    let Ok(comments) = board.latest_comments(task.number()).await else {
        return false;
    };
    let Some(verdict_ms) = comments.last().map(|comment| comment.created_ms) else {
        return false;
    };
    let gateway = sessions.project(&plan.project);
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
            Ok(Some(activity)) if activity <= verdict_ms
        ),
        None => false,
    }
}

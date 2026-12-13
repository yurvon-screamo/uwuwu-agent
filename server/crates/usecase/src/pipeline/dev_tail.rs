//! Хвост комментов и запасной носитель доставки границы дева (#1993):
//! курсор seen без own-среза — вердикт старше активности после компакции,
//! но остаётся доступным для блока промпта и запасного поста.

use super::actions::{tail_after_seen, WakeAct};
use super::tick::BoardPlan;
use crate::error::UsecaseResult;
use crate::ports::{CommentRef, TaskBoardRepo, TickStateStore};
use uwuwu_domain::Slot;

/// Предел отказов шагов доставки: компакт, пин агента, промпт.
pub(super) const DELIVERY_LIMIT: u32 = 3;

pub(super) struct Tail {
    pub(super) text: String,
    pub(super) last_id: Option<String>,
}

pub(super) async fn raw_tail(
    board: &dyn TaskBoardRepo,
    state: &dyn TickStateStore,
    plan: &BoardPlan,
    number: u64,
    session: &str,
) -> UsecaseResult<Tail> {
    let comments = board.latest_comments(number).await?;
    let seen = state.last_comment_id_for(&plan.board, number, Slot::Dev, session);
    // Правило едино для dev-границы (#2281/#2320): метка слота Dev.
    let spawned_at = state.last_spawn_ms(&plan.board, number, Slot::Dev);
    let tail = tail_after_seen(comments, seen.as_deref(), spawned_at);
    let last_id = tail.last().map(|c| c.id.clone());
    Ok(Tail {
        // Адресованные комменты (#2007: вопрос/ответ роли) в промпт
        // реализации не едут: дев — не адресат. Курсор двигается за весь
        // хвост (last_id выше), иначе они всплывут следующим тиком.
        text: tail
            .iter()
            .filter(|c| !state.addressed_comment(&plan.board, number, &c.id))
            // Каналы (#2399): граница разработки видит дев-семью
            // (Design|Dev+User+System) — вердикт плана не теряется.
            .filter(|c| c.channel.visible_to_slot(Slot::Dev))
            .map(|c: &CommentRef| c.body.as_str())
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        last_id,
    })
}

/// Отказ чтения хвоста не сбрасывает предел: запись остаётся на границе,
/// следующий тик повторит только запасной пост.
pub(super) async fn tail_or_hold(
    board_repo: &dyn TaskBoardRepo,
    state: &dyn TickStateStore,
    plan: &BoardPlan,
    number: u64,
    session: &str,
    admitted: bool,
) -> UsecaseResult<Option<Tail>> {
    match raw_tail(board_repo, state, plan, number, session).await {
        Ok(tail) => Ok(Some(tail)),
        Err(e) => {
            tracing::warn!(
                event = "stage.dev_boundary_tail_failed",
                number,
                error = %e,
                "Хвост недоступен — запись держится на пределе"
            );
            state.set_dev_boundary(&plan.board, number, Some((DELIVERY_LIMIT, admitted)));
            Ok(None)
        }
    }
}

/// Запасной носитель: свежий пост до снятия записи. Отказ хвоста или
/// поста держит запись на пределе — следующий тик повторит только пост.
pub(super) async fn give_up(
    board_repo: &dyn TaskBoardRepo,
    state: &dyn TickStateStore,
    plan: &BoardPlan,
    number: u64,
    session: &str,
    admitted: bool,
) -> UsecaseResult<Option<WakeAct>> {
    let Some(tail) = tail_or_hold(board_repo, state, plan, number, session, admitted).await? else {
        return Ok(Some(WakeAct::None));
    };
    let body = if admitted && !tail.text.is_empty() {
        format!(
            "Implementation phase for task #{number}: the plan is in the task body.\n{}",
            tail.text
        )
    } else {
        format!("Implementation phase for task #{number}: the plan is in the task body.")
    };
    if let Err(e) = board_repo.post_comment(number, &body).await {
        tracing::warn!(
            event = "stage.dev_boundary_post_failed",
            number,
            error = %e,
            "Запасной пост не опубликован — запись остаётся на пределе"
        );
        state.set_dev_boundary(&plan.board, number, Some((DELIVERY_LIMIT, admitted)));
        return Ok(Some(WakeAct::None));
    }
    state.set_dev_boundary(&plan.board, number, None);
    tracing::warn!(
        event = "stage.dev_boundary_delivery_gave_up",
        number,
        admitted,
        "Доставка границы дева прекращена: вердикт перенесён в свежий пост"
    );
    Ok(None)
}

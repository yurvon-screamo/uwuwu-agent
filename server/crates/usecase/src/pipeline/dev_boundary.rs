//! Компакт мастер-сессии дева на границе Plan review → In Progress (#1993):
//! доставляется через отдельную запись `dev_boundary`, не через общий
//! маркер re-entry. Компакт и промпт идут одним вызовом: после
//! compaction-сообщения вердикт перестаёт быть свежим по ADR-050, поэтому
//! текст берётся из сырого хвоста после seen без own-среза.

use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::actions::{spawn_prompt, WakeAct};
use crate::pipeline::tick::{BoardPlan, CupGate};
use crate::ports::CommentRef;
use uwuwu_domain::{Agent, Slot, Task};

/// Предел отказов шагов доставки: компакт, пин агента, промпт.
const DELIVERY_LIMIT: u32 = 3;

impl super::tick::TickUseCase {
    /// Доставка границы перед обычным разбором комментов. `Some` — ход
    /// решён (паузой/капом/успехом), `None` — записи нет или отказ
    /// передал доставку обычному wakeup-пути в том же вызове.
    pub(crate) async fn deliver_dev_boundary(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        cup: CupGate,
    ) -> UsecaseResult<Option<WakeAct>> {
        let Some((attempts, admitted)) = self.state.dev_boundary(&board.board, task.number())
        else {
            return Ok(None);
        };
        if cup.full() {
            tracing::info!(
                event = "dev_boundary.held_cup",
                number = task.number(),
                active = cup.active_now,
                cap = cup.policy.cup,
                "Доставка границы дева отложена: CUP cap"
            );
            return Ok(Some(WakeAct::Deferred));
        }
        if attempts >= DELIVERY_LIMIT {
            return self.give_up_dev_boundary(board, task, admitted).await;
        }
        if !self.session_idle(board, session).await {
            return Ok(Some(WakeAct::None));
        }
        let tail = self.raw_tail(board, task.number()).await?;
        let sessions = self.sessions.project(&board.project);
        let mut admitted_now = admitted;
        if !admitted_now {
            if let Err(e) = sessions.compact_session(session).await {
                return self.fail_dev_step(board, task, attempts, false, e).await;
            }
            admitted_now = true;
            self.state.set_dev_boundary(
                &board.board,
                task.number(),
                Some((attempts, admitted_now)),
            );
            if let Err(e) = self.state.save() {
                tracing::warn!(event = "dev_boundary.save_failed", error = %e, "Метка адмиссии не персистится");
            }
            tracing::info!(
                event = "stage.dev_boundary_compact_admitted",
                number = task.number(),
                session = %session,
                "Нативная компакция дева admitted до промпта"
            );
        }
        if let Some(agent) = Agent::of_slot(Slot::Dev) {
            if let Err(e) = sessions.switch_agent(session, agent).await {
                return self
                    .fail_dev_step(board, task, attempts, admitted_now, e)
                    .await;
            }
        }
        let prompt = format!(
            "{}\n\nImplementation phase. The approved plan is in the task body.\n{}",
            spawn_prompt(board, task, Slot::Dev),
            tail.text
        );
        if let Err(e) = sessions.prompt(session, &prompt).await {
            return self
                .fail_dev_step(board, task, attempts, admitted_now, e)
                .await;
        }
        if let Some(id) = tail.last_id {
            self.state
                .set_last_comment_id(&board.board, task.number(), &id);
        }
        self.state
            .set_dev_boundary(&board.board, task.number(), None);
        tracing::info!(
            event = "stage.dev_boundary_prompt_delivered",
            number = task.number(),
            session = %session,
            admitted,
            "Промпт реализации доставлен в компактнутую сессию дева"
        );
        Ok(Some(WakeAct::Woke))
    }

    /// Хвост комментов после seen без own-среза: вердикт старше активности
    /// после компакции, но остаётся доступным для блока промпта и поста.
    async fn raw_tail(&self, board: &BoardPlan, number: u64) -> UsecaseResult<Tail> {
        let comments = self.board.latest_comments(number).await?;
        let seen = self.state.last_comment_id(&board.board, number);
        let tail: Vec<CommentRef> = match seen.as_deref() {
            Some(id) => match comments.iter().position(|c| c.id == id) {
                Some(i) => comments.into_iter().skip(i + 1).collect(),
                None => comments.into_iter().next_back().into_iter().collect(),
            },
            None => comments.into_iter().next_back().into_iter().collect(),
        };
        let last_id = tail.last().map(|c| c.id.clone());
        Ok(Tail {
            text: tail
                .iter()
                .map(|c| c.body.as_str())
                .collect::<Vec<_>>()
                .join("\n\n---\n\n"),
            last_id,
        })
    }

    /// Отказ шага: счётчик в записи; по пределе — запасной пост до снятия
    /// записи и внутренний None (обычная доставка в том же вызове).
    async fn fail_dev_step(
        &self,
        board: &BoardPlan,
        task: &Task,
        attempts: u32,
        admitted: bool,
        error: UsecaseError,
    ) -> UsecaseResult<Option<WakeAct>> {
        let next = attempts + 1;
        tracing::warn!(
            event = "stage.dev_boundary_compact_failed",
            number = task.number(),
            admitted,
            attempts = next,
            error = %error,
            "Шаг доставки границы дева отклонён"
        );
        if next < DELIVERY_LIMIT {
            self.state
                .set_dev_boundary(&board.board, task.number(), Some((next, admitted)));
            return Ok(Some(WakeAct::None));
        }
        self.give_up_dev_boundary(board, task, admitted).await
    }

    /// Запасной носитель: свежий пост до снятия записи. Err поста держит
    /// запись открытой — следующий тик повторит только пост.
    async fn give_up_dev_boundary(
        &self,
        board: &BoardPlan,
        task: &Task,
        admitted: bool,
    ) -> UsecaseResult<Option<WakeAct>> {
        let tail = self.raw_tail(board, task.number()).await?;
        let body = if admitted && !tail.text.is_empty() {
            format!(
                "Implementation phase for task #{}: approved plan is in the task body.\n{}",
                task.number(),
                tail.text
            )
        } else {
            format!(
                "Implementation phase for task #{}: approved plan is in the task body.",
                task.number()
            )
        };
        if let Err(e) = self.board.post_comment(task.number(), &body).await {
            tracing::warn!(
                event = "dev_boundary.post_failed",
                number = task.number(),
                error = %e,
                "Запасной пост не опубликован — запись остаётся открытой"
            );
            return Ok(Some(WakeAct::None));
        }
        self.state
            .set_dev_boundary(&board.board, task.number(), None);
        tracing::warn!(
            event = "stage.dev_boundary_delivery_gave_up",
            number = task.number(),
            admitted,
            "Доставка границы дева прекращена: вердикт перенесён в свежий пост"
        );
        Ok(None)
    }
}

struct Tail {
    text: String,
    last_id: Option<String>,
}

//! Компакт мастер-сессии дева на границе Plan review → In Progress (#1993):
//! доставляется через отдельную запись `dev_boundary`, не через общий
//! маркер re-entry. Компакт и промпт идут одним вызовом: после
//! compaction-сообщения вердикт перестаёт быть свежим по ADR-050, поэтому
//! текст берётся из сырого хвоста после seen без own-среза.

use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::actions::{spawn_prompt, tail_after_seen, WakeAct};
use crate::pipeline::tick::{BoardPlan, CupGate};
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
                event = "stage.dev_boundary_held_cup",
                number = task.number(),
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
        let sessions = self.sessions.project(&board.project);
        let mut admitted_now = admitted;
        if !admitted_now {
            // Вторая заявка на компактирующую сессию не нужна: живой
            // running-ход уже пишет compaction-сообщение (#1857).
            if let Some(age) = sessions.compaction_running_ms(session).await? {
                tracing::debug!(
                    event = "stage.dev_boundary_compaction_running",
                    number = task.number(),
                    age_ms = age,
                    "Компакция уже идёт — повторной заявки нет"
                );
                return Ok(Some(WakeAct::None));
            }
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
                tracing::warn!(event = "stage.dev_boundary_save_failed", error = %e, "Метка адмиссии не персистится");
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
        let tail = self.raw_tail(board, task.number()).await?;
        let prompt = format!(
            "{}\n\nImplementation phase. The plan is in the task body.\n{}",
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
            admitted = admitted_now,
            "Промпт реализации доставлен в компактнутую сессию дева"
        );
        Ok(Some(WakeAct::Woke))
    }

    /// Хвост комментов после seen без own-среза: вердикт старше активности
    /// после компакции, но остаётся доступным для блока промпта и поста.
    async fn raw_tail(&self, board: &BoardPlan, number: u64) -> UsecaseResult<Tail> {
        let comments = self.board.latest_comments(number).await?;
        let seen = self.state.last_comment_id(&board.board, number);
        let tail = tail_after_seen(comments, seen.as_deref());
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

    /// Отказ шага: потеря сессии идёт в штатную маршрутизацию; прочие
    /// отказы считаются до предела, затем запасной пост до снятия записи.
    async fn fail_dev_step(
        &self,
        board: &BoardPlan,
        task: &Task,
        attempts: u32,
        admitted: bool,
        error: UsecaseError,
    ) -> UsecaseResult<Option<WakeAct>> {
        if matches!(error, UsecaseError::SessionNotFound(_)) {
            return Err(error);
        }
        let next = attempts + 1;
        tracing::warn!(
            event = "stage.dev_boundary_step_failed",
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
    /// запись на пределе — следующий тик повторит только пост.
    async fn give_up_dev_boundary(
        &self,
        board: &BoardPlan,
        task: &Task,
        admitted: bool,
    ) -> UsecaseResult<Option<WakeAct>> {
        let tail = self.raw_tail(board, task.number()).await?;
        let body = if admitted && !tail.text.is_empty() {
            format!(
                "Implementation phase for task #{}: the plan is in the task body.\n{}",
                task.number(),
                tail.text
            )
        } else {
            format!(
                "Implementation phase for task #{}: the plan is in the task body.",
                task.number()
            )
        };
        if let Err(e) = self.board.post_comment(task.number(), &body).await {
            tracing::warn!(
                event = "stage.dev_boundary_post_failed",
                number = task.number(),
                error = %e,
                "Запасной пост не опубликован — запись остаётся на пределе"
            );
            self.state.set_dev_boundary(
                &board.board,
                task.number(),
                Some((DELIVERY_LIMIT, admitted)),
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

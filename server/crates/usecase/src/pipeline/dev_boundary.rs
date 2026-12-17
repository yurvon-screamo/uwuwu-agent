//! Компакт мастер-сессии дева на границе Plan review → In Progress (#1993):
//! доставляется через отдельную запись `dev_boundary`, не через общий
//! маркер re-entry. Компакт и промпт идут одним вызовом: после
//! compaction-сообщения вердикт перестаёт быть свежим по ADR-050, поэтому
//! текст берётся из сырого хвоста после seen без own-среза.
//! Здесь же живёт доставка возврата из паузы `dev_resume` (#2271 срез D):
//! та же геометрия доставки, но без компакции.

use super::actions::{spawn_prompt, WakeAct};
use super::dev_steps::Admission;
use super::dev_tail::{give_up, raw_tail, DELIVERY_LIMIT};
use super::tick::{BoardPlan, CupGate, TickUseCase};
use crate::error::{UsecaseError, UsecaseResult};
use uwuwu_domain::{Agent, Slot, Task};

impl TickUseCase {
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
            return give_up(
                self.board.as_ref(),
                self.state.as_ref(),
                board,
                task.number(),
                session,
                admitted,
            )
            .await;
        }
        if !self.session_idle(board, session).await {
            return Ok(Some(WakeAct::None));
        }
        let admitted = match self
            .admit_dev_compaction(board, task, session, attempts, admitted)
            .await?
        {
            Admission::Ready(admitted) => admitted,
            Admission::Stop(act) => return Ok(act),
        };
        if let Some(act) = self
            .pin_dev_agent(board, task, session, attempts, admitted)
            .await?
        {
            return Ok(Some(act));
        }
        self.deliver_dev_prompt(board, task, session, attempts, admitted)
            .await
    }

    /// Доставка возврата из паузы (#2271 срез D): та же геометрия, что у
    /// границы (attempts/DELIVERY_LIMIT, CUP-held, запасной пост), но
    /// без `admit_dev_compaction` — история реализации продолжается.
    /// `Some` — ход решён, `None` — записи нет или give-up передал
    /// доставку обычному wakeup-пути в том же вызове.
    pub(crate) async fn deliver_dev_resume(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        cup: CupGate,
    ) -> UsecaseResult<Option<WakeAct>> {
        let Some(attempts) = self.state.dev_resume(&board.board, task.number()) else {
            return Ok(None);
        };
        if cup.full() {
            tracing::info!(
                event = "stage.dev_resume_held_cup",
                number = task.number(),
                "Доставка возврата из паузы отложена: CUP cap"
            );
            return Ok(Some(WakeAct::Deferred));
        }
        if attempts >= DELIVERY_LIMIT {
            return self.give_up_dev_resume(board, task, session).await;
        }
        if !self.session_idle(board, session).await {
            return Ok(Some(WakeAct::None));
        }
        let gw = self.sessions.project(&board.project);
        if let Some(agent) = Agent::of_slot(Slot::Dev) {
            if let Err(e) = gw.switch_agent(session, agent).await {
                return self
                    .fail_dev_resume(board, task, session, attempts, e)
                    .await;
            }
        }
        let tail = match raw_tail(
            self.board.as_ref(),
            self.state.as_ref(),
            board,
            task.number(),
            session,
        )
        .await
        {
            Ok(tail) => tail,
            Err(e) => {
                tracing::warn!(
                    event = "stage.dev_resume_tail_failed",
                    number = task.number(),
                    error = %e,
                    "Хвост недоступен — запись dev_resume держится на пределе"
                );
                self.state
                    .set_dev_resume(&board.board, task.number(), Some(DELIVERY_LIMIT));
                return Ok(Some(WakeAct::None));
            }
        };
        let hint = super::actions::after_tester_fail(
            Slot::Dev,
            self.state.tester_fail_state(&board.board, task.number()),
        );
        let prompt = format!(
            "{}\n\nImplementation phase. The plan is in the task body.\n{}",
            spawn_prompt(board, task, Slot::Dev, session, hint),
            tail.text
        );
        if let Err(e) = gw.prompt(session, &prompt).await {
            return self
                .fail_dev_resume(board, task, session, attempts, e)
                .await;
        }
        if let Some(id) = tail.last_id {
            self.state.set_last_comment_id_for(
                &board.board,
                task.number(),
                Slot::Dev,
                session,
                &id,
            );
        }
        self.state.set_dev_resume(&board.board, task.number(), None);
        tracing::info!(
            event = "stage.dev_resume_prompt_delivered",
            number = task.number(),
            session = %session,
            "Промпт реализации доставлен в сессию дева после паузы (без компакции)"
        );
        Ok(Some(WakeAct::Woke))
    }

    /// Отказ шага возврата: потеря сессии — в штатную маршрутизацию;
    /// прочие отказы считаются до предела, затем запасной пост.
    async fn fail_dev_resume(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        attempts: u32,
        error: UsecaseError,
    ) -> UsecaseResult<Option<WakeAct>> {
        if matches!(error, UsecaseError::SessionNotFound(_)) {
            return Err(error);
        }
        let next = attempts + 1;
        tracing::warn!(
            event = "stage.dev_resume_step_failed",
            number = task.number(),
            attempts = next,
            error = %error,
            "Шаг доставки возврата из паузы отклонён"
        );
        if next < DELIVERY_LIMIT {
            self.state
                .set_dev_resume(&board.board, task.number(), Some(next));
            return Ok(Some(WakeAct::None));
        }
        self.give_up_dev_resume(board, task, session).await
    }

    /// Запасной носитель возврата: свежий пост до снятия записи.
    /// Отказ хвоста или поста держит запись на пределе.
    async fn give_up_dev_resume(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
    ) -> UsecaseResult<Option<WakeAct>> {
        let number = task.number();
        let tail = match raw_tail(
            self.board.as_ref(),
            self.state.as_ref(),
            board,
            number,
            session,
        )
        .await
        {
            Ok(tail) => tail,
            Err(e) => {
                tracing::warn!(
                    event = "stage.dev_resume_tail_failed",
                    number,
                    error = %e,
                    "Хвост недоступен — запись dev_resume держится на пределе"
                );
                self.state
                    .set_dev_resume(&board.board, number, Some(DELIVERY_LIMIT));
                return Ok(Some(WakeAct::None));
            }
        };
        let body = if tail.text.is_empty() {
            format!("Implementation phase for task #{number}: the plan is in the task body.")
        } else {
            format!(
                "Implementation phase for task #{number}: the plan is in the task body.\n{}",
                tail.text
            )
        };
        if let Err(e) = self.board.post_comment(number, &body).await {
            tracing::warn!(
                event = "stage.dev_resume_post_failed",
                number,
                error = %e,
                "Запасной пост не опубликован — запись dev_resume остаётся на пределе"
            );
            self.state
                .set_dev_resume(&board.board, number, Some(DELIVERY_LIMIT));
            return Ok(Some(WakeAct::None));
        }
        self.state.set_dev_resume(&board.board, number, None);
        tracing::warn!(
            event = "stage.dev_resume_gave_up",
            number,
            "Доставка возврата из паузы прекращена: текст перенесён в свежий пост"
        );
        Ok(None)
    }
}

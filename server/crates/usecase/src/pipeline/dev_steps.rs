//! Шаги доставки границы дева (#1993): компакция, пин агента, промпт.
//! Оркестрация шагов — в `dev_boundary`.

use super::actions::{spawn_prompt, WakeAct};
use super::dev_tail::{give_up, tail_or_hold, DELIVERY_LIMIT};
use super::tick::{BoardPlan, TickUseCase};
use crate::error::{UsecaseError, UsecaseResult};
use uwuwu_domain::{Agent, Slot, Task};

/// Результат заявки на компакцию: флаг адмиссии или решение остановить тик.
pub(super) enum Admission {
    Ready(bool),
    Stop(Option<WakeAct>),
}

impl TickUseCase {
    /// Нативная компакция до промпта. Идущий running-ход повторно не
    /// адмитится (#1857); метка адмиссии сохраняется до доставки промпта.
    pub(super) async fn admit_dev_compaction(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        attempts: u32,
        admitted: bool,
    ) -> UsecaseResult<Admission> {
        if admitted {
            return Ok(Admission::Ready(true));
        }
        let gateway = self.sessions.project(&board.project);
        if let Some(age) = gateway.compaction_running_ms(session).await? {
            tracing::debug!(
                event = "stage.dev_boundary_compaction_running",
                number = task.number(),
                age_ms = age,
                "Компакция уже идёт — повторной заявки нет"
            );
            return Ok(Admission::Stop(Some(WakeAct::None)));
        }
        if let Err(e) = gateway.compact_session(session).await {
            return Ok(Admission::Stop(
                self.fail_dev_step(board, task, session, attempts, false, e)
                    .await?,
            ));
        }
        self.state
            .set_dev_boundary(&board.board, task.number(), Some((attempts, true)));
        if let Err(e) = self.state.save() {
            tracing::warn!(
                event = "stage.dev_boundary_save_failed",
                error = %e,
                "Метка адмиссии не персистится"
            );
        }
        tracing::info!(
            event = "stage.dev_boundary_compact_admitted",
            number = task.number(),
            session = %session,
            "Нативная компакция дева admitted до промпта"
        );
        Ok(Admission::Ready(true))
    }

    /// Пин агента слота перед ходом (#1300) — как на будильнике.
    pub(super) async fn pin_dev_agent(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        attempts: u32,
        admitted: bool,
    ) -> UsecaseResult<Option<WakeAct>> {
        let Some(agent) = Agent::of_slot(Slot::Dev) else {
            return Ok(None);
        };
        if let Err(e) = self
            .sessions
            .project(&board.project)
            .switch_agent(session, agent)
            .await
        {
            return self
                .fail_dev_step(board, task, session, attempts, admitted, e)
                .await;
        }
        Ok(None)
    }

    /// Штатный промпт дева с сырым хвостом после seen и сдвиг курсора.
    pub(super) async fn deliver_dev_prompt(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        attempts: u32,
        admitted: bool,
    ) -> UsecaseResult<Option<WakeAct>> {
        let Some(tail) = tail_or_hold(
            self.board.as_ref(),
            self.state.as_ref(),
            board,
            task.number(),
            session,
            admitted,
        )
        .await?
        else {
            return Ok(Some(WakeAct::None));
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
        if let Err(e) = self
            .sessions
            .project(&board.project)
            .prompt(session, &prompt)
            .await
        {
            return self
                .fail_dev_step(board, task, session, attempts, admitted, e)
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

    /// Отказ шага: потеря сессии идёт в штатную маршрутизацию; прочие
    /// отказы считаются до предела, затем запасной пост до снятия записи.
    pub(super) async fn fail_dev_step(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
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
        give_up(
            self.board.as_ref(),
            self.state.as_ref(),
            board,
            task.number(),
            session,
            admitted,
        )
        .await
    }
}

//! Компакт мастер-сессии дева на границе Plan review → In Progress (#1993):
//! доставляется через отдельную запись `dev_boundary`, не через общий
//! маркер re-entry. Компакт и промпт идут одним вызовом: после
//! compaction-сообщения вердикт перестаёт быть свежим по ADR-050, поэтому
//! текст берётся из сырого хвоста после seen без own-среза.

use super::actions::WakeAct;
use super::dev_steps::Admission;
use super::dev_tail::{give_up, DELIVERY_LIMIT};
use super::tick::{BoardPlan, CupGate, TickUseCase};
use crate::error::UsecaseResult;
use uwuwu_domain::{Slot, Task};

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
                Slot::Dev,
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
}

//! Переход строки в стадию: судьба ячейки сессии на раунд (#1626/#1607).
//! Вынесено из тика, чтобы оркестратор не разрастался.

use super::tick::{BoardPlan, TickUseCase};
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::Liveness;
use uwuwu_domain::{Slot, Task};

impl TickUseCase {
    /// Вход строки в стадию = раунд слота. Канон мастер-сессий (#1626,
    /// владелец 25.11.2026 дословно: «1 задача = 1 сессия на каждый этап
    /// ревью и между циклами мы их не меняем»): живая сессия ревьювера
    /// (PlanReview/ResultReview/TestReview) сохраняется между циклами
    /// задачи в пределах своей стадии — риск замыленности обыгран
    /// детерминированным компактом перед каждым новым циклом (п.2
    /// постановки: «автокомпактом этой сессии перед тем как делать к ней
    /// новый цикл»). Дев-семья (Design/Dev) — как раньше: живая едина
    /// между этапами и откатами (требование владельца). Тест-слот —
    /// мастер-сессия тестера (#1607, владелец 24.11: «Сессия тестера
    /// должна быть едина на задачу»): живая ячейка переживает вход
    /// в Testing, повторный вход доставляет re-entry wake с
    /// дельта-промптом wakeup-путём. Снимается только мёртвая ячейка
    /// (любого слота — она блокирует разворот кика навсегда, #397);
    /// спавн/респавн несёт свежий промпт. Изоляция этапов и задач сохранена: план/код/
    /// тест-ревью — три разные сессии (п.1 постановки дословно), чужая
    /// задача — чужая строка. Unknown (serve недоступен) мёртвой не
    /// считается — консервативно, dead-детект wakeup-пути подхватит
    /// строку на следующем тике.
    /// Возвращает очищенный клон строки (тик работает с ним как с тенью).
    pub(crate) async fn transition_clear_slot(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        boundary: bool,
    ) -> UsecaseResult<Option<Task>> {
        let Some(session) = task.session_of(slot) else {
            // первое вхождение в стадию: ячейки нет — спавн понесёт промпт
            return Ok(None);
        };
        // Канон мастер-сессий (#1626 + #1607): живая ячейка переживает
        // вход в стадию — снимается только мёртвая (она блокирует
        // разворот кика навсегда, #397). Ревьюверы — компакт + раунд-промпт
        // в неё же; тестер (#1607) — re-entry wake с дельта-промптом.
        let keep = self
            .sessions
            .project(&board.project)
            .liveness(session)
            .await
            != Liveness::Dead;
        if keep {
            if slot.is_review() {
                // Мастер-сессия ревьювера живёт: новый цикл = компакт +
                // раунд-промпт в неё же (срез 2 #1626). Доставка —
                // wakeup-путём (пик/CUP-гейты, ретрай, lost-маршрутизация):
                // pending-маркер в state.
                self.state
                    .set_round_reentry_pending(&board.board, task.number());
                tracing::info!(
                    event = "stage.reentry_keep",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    session = %session,
                    "Re-entry в ревью-стадию: сессия сохранена — компакт и раунд-промпт доставляются в неё же"
                );
            } else if slot == Slot::Test {
                // Мастер-сессия тестера живёт: повторный вход в Testing —
                // re-entry wake с дельта-промптом в неё же (#1607).
                // Доставка — wakeup-путём, тот же pending-маркер (#1626):
                // пустой хвост → re-entry wake, чужой хвост → wakeup.
                self.state
                    .set_round_reentry_pending(&board.board, task.number());
                tracing::info!(
                    event = "stage.reentry_keep",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    session = %session,
                    "Re-entry в Testing: сессия тестера сохранена — дельта-промпт доставляется в неё же"
                );
            } else if slot == Slot::Dev && boundary {
                // Компакт на границе плана: отдельная запись, не общий
                // маркер — чужой ре-entry маркер не должен компактить дева.
                self.state
                    .set_dev_boundary(&board.board, task.number(), Some((0, false)));
                tracing::info!(
                    event = "stage.dev_boundary_marked",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    session = %session,
                    "Граница дева: компакт и вердикт доставляются в ту же сессию"
                );
            }
            return Ok(None);
        }
        self.board
            .clear_session(&board.board, task.number(), slot)
            .await?;
        let mut cleared = task.clone();
        cleared.clear_slot_session(slot);
        // новый раунд: кулдаун прошлого не переносится
        self.state.clear_spawn_ms(&board.board, task.number(), slot);
        tracing::info!(
            event = "stage.dead_cell_cleared",
            number = task.number(),
            slot = naming::slot_key(slot),
            session = %session,
            "Переход стадии: ячейка снята (мёртвая сессия) — спавн с новым промптом"
        );
        Ok(Some(cleared))
    }
}

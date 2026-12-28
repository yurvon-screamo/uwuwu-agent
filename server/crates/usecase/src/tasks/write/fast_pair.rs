//! Гард `task_claim` для мастер-пары (uwuwu#3258).

use super::*;

impl TaskWriteUseCase {
    /// Сессия пары не заявляет ячейку строки: claim вывел бы строку из
    /// области пары, а построчный проход повёл бы сессию пары как строку.
    /// Отказ до записи.
    pub(super) async fn pair_claim_guard(&self, number: u64, session: &str) -> UsecaseResult<()> {
        let project = self.project_of_number(number).await;
        if let MasterRoleLookup::Found(role) = self
            .state
            .master_role_of_session(session, project.as_deref())
        {
            if crate::pipeline::FAST_PAIR_ROLES.contains(&role.as_str()) {
                return Err(UsecaseError::Board(format!(
                    "claim #{number}: сессия мастер-пары не заявляет ячейку строки (uwuwu#3258)"
                )));
            }
        }
        Ok(())
    }
}

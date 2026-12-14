//! Lookup владельца сессии в task_sessions (#2496 срез 2): источник
//! различения «сессия снесена / сессии не было» для вердикта
//! session_export. Все строки включая cleared, новейшая первой.

use super::PostgresBoard;
use crate::db;
use uwuwu_usecase::{SessionOwner, UsecaseResult};

impl PostgresBoard {
    pub(crate) async fn w_session_owner_by_id_or_prefix(
        &self,
        session: &str,
    ) -> UsecaseResult<Vec<SessionOwner>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        // left(session_id, len) = $1 — точный матч и префикс одним
        // предикатом без LIKE-подстановочных знаков в аргументе.
        let rows = client
            .query(
                "SELECT number, slot, session_id, \
                 to_char(claimed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS claimed_at, \
                 to_char(cleared_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS cleared_at \
                 FROM task_sessions \
                 WHERE left(session_id, length($1)) = $1 \
                 ORDER BY id DESC",
                &[&session],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| SessionOwner {
                number: r.get::<_, i64>("number") as u64,
                slot: r.get("slot"),
                session_id: r.get("session_id"),
                claimed_at: r.get("claimed_at"),
                cleared_at: r.get("cleared_at"),
            })
            .collect())
    }
}

//! CleanBoardRepo поверх PostgreSQL (#1531): soft-delete с гардами.

use super::{event, not_found, PostgresBoard};
use crate::db;
use async_trait::async_trait;
use std::collections::HashMap;
use uwuwu_usecase::{CleanBoardRepo, IssueProbe, RowBinding, UsecaseError, UsecaseResult};

#[async_trait]
impl CleanBoardRepo for PostgresBoard {
    async fn fresh_index(&self, board: &str) -> UsecaseResult<HashMap<u64, RowBinding>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let project = self.project_of(board);
        let rows = match &project {
            Some(p) => client
                .query("SELECT number, status FROM tasks WHERE project = $1", &[p])
                .await
                .map_err(db::map_err)?,
            None => client
                .query("SELECT number, status FROM tasks", &[])
                .await
                .map_err(db::map_err)?,
        };
        let mut map = HashMap::new();
        for r in &rows {
            let number = r.get::<_, i64>("number") as u64;
            let status_raw: String = r.get("status");
            map.insert(
                number,
                RowBinding {
                    item_id: number,
                    status_raw: if status_raw.is_empty() {
                        None
                    } else {
                        Some(status_raw)
                    },
                },
            );
        }
        Ok(map)
    }

    async fn fresh_issue(&self, number: u64) -> UsecaseResult<Option<IssueProbe>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT title, body, (closed_at IS NOT NULL) AS is_closed FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.map(|r| IssueProbe {
            title: r.get("title"),
            open: !r.get::<_, bool>("is_closed"),
            body: r.get("body"),
        }))
    }

    async fn remove_row(&self, _board: &str, number: u64, item_id: u64) -> UsecaseResult<()> {
        if item_id != number {
            return Err(UsecaseError::Board(format!(
                "delete item #{number} (item {item_id}): не применилось (HTTP 404)"
            )));
        }
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute(
                "UPDATE tasks SET prev_status = status, status = 'Deleted', updated_at = now() \
                 WHERE number = $1 AND status <> 'Deleted'",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(UsecaseError::Board(format!(
                "delete item #{number}: не применилось (HTTP 404)"
            )));
        }
        event(&tx, Some(number as i64), "soft_delete", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn restore_row(
        &self,
        _board: &str,
        number: u64,
        status_raw: Option<&str>,
    ) -> UsecaseResult<u64> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_opt(
                "SELECT prev_status, status FROM tasks WHERE number = $1 FOR UPDATE",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(not_found(number));
        };
        let cur: String = row.get("status");
        let raw_given = status_raw.is_some_and(|s| !s.trim().is_empty());
        if !raw_given && cur != "Deleted" {
            // Живая строка без status_raw: оракул статус не трогает.
            tx.commit().await.map_err(db::map_err)?;
            return Ok(number);
        }
        let target = status_raw
            .filter(|s| !s.trim().is_empty())
            .map(|s| uwuwu_usecase::status_name(uwuwu_usecase::parse_status(s)).to_string())
            .or_else(|| row.get::<_, Option<String>>("prev_status"))
            .unwrap_or_else(|| "Todo".into());
        tx.execute(
            "UPDATE tasks SET status = $1, prev_status = NULL, updated_at = now() WHERE number = $2",
            &[&target, &(number as i64)],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number as i64), "restore", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(number)
    }
}

//! PG-адаптер порта метаданных вложений (#2374): таблица `attachments`
//! миграции V10. `link` валидирует все id в транзакции до записей —
//! непригодный id отказывает привязку целиком.

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use uwuwu_domain::AttachmentId;
use uwuwu_usecase::{AttachmentMeta, AttachmentRepo, AttachmentState, UsecaseError, UsecaseResult};

const COLS: &str = "id::text AS id, blob_key, project, task_number, comment_id, \
     filename, content_type, size, sha256, state, created_by, \
     (extract(epoch from created_at)*1000)::bigint AS created_ms";

fn row_meta(row: &tokio_postgres::Row) -> UsecaseResult<AttachmentMeta> {
    let state_raw = row.get::<_, String>("state");
    let state = AttachmentState::parse(&state_raw).ok_or_else(|| {
        UsecaseError::Blob(format!("attachment state {state_raw} is not canonical"))
    })?;
    let id_raw = row.get::<_, String>("id");
    let id = AttachmentId::parse(&id_raw)
        .ok_or_else(|| UsecaseError::Blob(format!("attachment id {id_raw} is not uuid v4")))?;
    Ok(AttachmentMeta {
        id,
        blob_key: row.get("blob_key"),
        project: row.get("project"),
        task_number: row.get("task_number"),
        comment_id: row.get("comment_id"),
        filename: row.get("filename"),
        content_type: row.get("content_type"),
        size: row.get::<_, Option<i64>>("size").map(|s| s as u64),
        sha256: row.get("sha256"),
        state,
        created_by: row.get("created_by"),
        created_ms: row.get("created_ms"),
    })
}

#[async_trait]
impl AttachmentRepo for PostgresBoard {
    async fn insert(&self, meta: &AttachmentMeta) -> UsecaseResult<()> {
        let client = crate::db::checkout(self.pool(), "board.attachments")
            .await
            .map_err(db::map_err)?;
        client
            .execute(
                "INSERT INTO attachments (id, blob_key, project, task_number, comment_id, \
                 filename, content_type, size, sha256, state, created_by) \
                 VALUES ($1::text::uuid,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
                &[
                    &meta.id.as_str().to_string(),
                    &meta.blob_key,
                    &meta.project,
                    &meta.task_number,
                    &meta.comment_id,
                    &meta.filename,
                    &meta.content_type,
                    &meta.size.map(|s| s as i64),
                    &meta.sha256,
                    &meta.state.as_str().to_string(),
                    &meta.created_by,
                ],
            )
            .await
            .map_err(db::map_err)?;
        Ok(())
    }

    async fn get(&self, id: &AttachmentId) -> UsecaseResult<Option<AttachmentMeta>> {
        let client = crate::db::checkout(self.pool(), "board.attachments")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                &format!("SELECT {COLS} FROM attachments WHERE id = $1::text::uuid"),
                &[&id.as_str().to_string()],
            )
            .await
            .map_err(db::map_err)?;
        row.as_ref().map(row_meta).transpose()
    }

    async fn mark_ready(&self, id: &AttachmentId, size: u64, sha256: &str) -> UsecaseResult<()> {
        let client = crate::db::checkout(self.pool(), "board.attachments")
            .await
            .map_err(db::map_err)?;
        let done = client
            .execute(
                "UPDATE attachments SET state = 'ready', size = $2, sha256 = $3 WHERE id = $1::text::uuid",
                &[
                    &id.as_str().to_string(),
                    &(size as i64),
                    &sha256.to_string(),
                ],
            )
            .await
            .map_err(db::map_err)?;
        if done == 0 {
            return Err(UsecaseError::Blob(format!(
                "attachment {} not found on mark_ready",
                id.as_str()
            )));
        }
        Ok(())
    }

    async fn link(
        &self,
        ids: &[AttachmentId],
        task: i64,
        comment: Option<i64>,
        project: &str,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(self.pool(), "board.attachments")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        for id in ids {
            let row = tx
                .query_opt(
                    "SELECT project, task_number, comment_id FROM attachments WHERE id = $1::text::uuid \
                     FOR UPDATE",
                    &[&id.as_str().to_string()],
                )
                .await
                .map_err(db::map_err)?;
            let Some(row) = row else {
                return Err(UsecaseError::Blob(format!(
                    "attachment {} not found",
                    id.as_str()
                )));
            };
            let owner_project = row.get::<_, String>("project");
            let bound_task = row.get::<_, Option<i64>>("task_number");
            let bound_comment = row.get::<_, Option<i64>>("comment_id");
            if owner_project != project {
                return Err(UsecaseError::Blob(format!(
                    "attachment {} belongs to project {owner_project} not {project}",
                    id.as_str()
                )));
            }
            if bound_task.is_some() || bound_comment.is_some() {
                return Err(UsecaseError::Blob(format!(
                    "attachment {} is already linked (task {bound_task:?}, comment {bound_comment:?})",
                    id.as_str()
                )));
            }
        }
        for id in ids {
            tx.execute(
                "UPDATE attachments SET task_number = $2, comment_id = $3 \
                 WHERE id = $1::text::uuid AND task_number IS NULL AND comment_id IS NULL",
                &[&id.as_str().to_string(), &task, &comment],
            )
            .await
            .map_err(db::map_err)?;
        }
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn list_gc_candidates(
        &self,
        cutoff_ms: i64,
        limit: usize,
    ) -> UsecaseResult<Vec<AttachmentMeta>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                &format!(
                    "SELECT {COLS} FROM attachments \
                     WHERE created_at < to_timestamp($1::bigint / 1000) \
                     AND ((task_number IS NULL AND comment_id IS NULL) OR state = 'pending') \
                     ORDER BY created_at, id LIMIT $2"
                ),
                &[&cutoff_ms, &(limit as i64)],
            )
            .await
            .map_err(db::map_err)?;
        rows.iter().map(row_meta).collect()
    }

    async fn claim_gc_candidate(
        &self,
        id: &AttachmentId,
        cutoff_ms: i64,
    ) -> UsecaseResult<Option<AttachmentMeta>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let row = client
            .query_opt(
                &format!(
                    "DELETE FROM attachments \
                     WHERE id = $1::text::uuid \
                     AND created_at < to_timestamp($2::bigint / 1000) \
                     AND ((task_number IS NULL AND comment_id IS NULL) OR state = 'pending') \
                     RETURNING {COLS}"
                ),
                &[&id.as_str().to_string(), &cutoff_ms],
            )
            .await
            .map_err(db::map_err)?;
        row.as_ref().map(row_meta).transpose()
    }

    async fn list_for_task(&self, task: i64) -> UsecaseResult<Vec<AttachmentMeta>> {
        let client = crate::db::checkout(self.pool(), "board.attachments")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                &format!(
                    "SELECT {COLS} FROM attachments \
                     WHERE task_number = $1 ORDER BY created_at, id"
                ),
                &[&task],
            )
            .await
            .map_err(db::map_err)?;
        rows.iter().map(row_meta).collect()
    }
}

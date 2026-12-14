//! GoalsRepo, IssueIndexSource и CRUD целей поверх PostgreSQL (#1531).

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use uwuwu_usecase::{Goal, IssueCommentDigest, IssueDigest, IssueIndexSource, UsecaseResult};

#[async_trait]
impl uwuwu_usecase::GoalsRepo for PostgresBoard {
    async fn open_goals(&self, project: &str) -> UsecaseResult<Vec<Goal>> {
        let client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT id, title, body FROM goals WHERE project = $1 AND status = 'open' ORDER BY id",
                &[&project],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| {
                let body: String = r.get("body");
                Goal {
                    number: r.get::<_, i64>("id") as u64,
                    title: r.get("title"),
                    gist: uwuwu_usecase::gist_of(&body),
                }
            })
            .collect())
    }
}

#[async_trait]
impl IssueIndexSource for PostgresBoard {
    async fn recent_issues(&self, limit: usize) -> UsecaseResult<Vec<IssueDigest>> {
        let client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number, title, statement, result FROM tasks ORDER BY number DESC LIMIT $1",
                &[&(limit as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| IssueDigest {
                number: r.get::<_, i64>("number") as u64,
                title: r.get("title"),
                body: uwuwu_domain::compose_body(
                    &r.get::<_, String>("statement"),
                    &r.get::<_, String>("result"),
                ),
            })
            .collect())
    }

    /// Непроиндексированные комментарии (uwuwu#2367): слага
    /// task-<номер>-c<id> ещё нет в search_meta той же БД; новейшие
    /// первыми — свежий комментарий дотягивается первым тиком,
    /// хвост корпуса добирается следующими. Фильтра по проекту/статусу
    /// нет (паритет с recent_issues).
    async fn pending_issue_comments(&self, limit: usize) -> UsecaseResult<Vec<IssueCommentDigest>> {
        let client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT c.id, c.number, c.actor_kind, c.actor_ref, \
                 to_char(c.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day, c.body \
                 FROM task_comments c \
                 WHERE NOT EXISTS (SELECT 1 FROM search_meta m \
                   WHERE m.slug = 'task-' || c.number::text || '-c' || c.id::text) \
                 ORDER BY c.id DESC LIMIT $1",
                &[&(limit as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| IssueCommentDigest {
                comment_id: r.get::<_, i64>("id"),
                number: r.get::<_, i64>("number") as u64,
                actor_kind: r.get("actor_kind"),
                actor_ref: r.get("actor_ref"),
                created_day: r.get("day"),
                body: r.get("body"),
            })
            .collect())
    }
}

/// Rename статуса на PG-носителе (#1531): имена статусов — канон кода
/// (naming.rs), а не опции доски; операция честно отказывает, каталог
/// и распределение отдаются из домена и таблицы tasks.
impl PostgresBoard {
    /// Создание цели из UI: id — глобальная последовательность goals_id_seq,
    /// журнал — в той же транзакции (Common-4 ревью).
    pub async fn create_goal(
        &self,
        project: &str,
        title: &str,
        body: &str,
        status: &str,
    ) -> UsecaseResult<i64> {
        let status = if status == "closed" { "closed" } else { "open" };
        let mut client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_one(
                "INSERT INTO goals (id, project, title, body, status) \
                 VALUES (nextval('goals_id_seq'), $1, $2, $3, $4) RETURNING id",
                &[&project, &title, &body, &status],
            )
            .await
            .map_err(db::map_err)?;
        let id: i64 = row.get("id");
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "goal_create",
            &format!("{{\"goal\":{id},\"project\":\"{project}\"}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(id)
    }

    /// Правка цели: затронутый ряд обязателен, журнал в той же транзакции.
    pub async fn edit_goal(
        &self,
        id: i64,
        title: Option<&str>,
        body: Option<&str>,
        status: Option<&str>,
    ) -> UsecaseResult<bool> {
        let mut client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        if let Some(t) = title {
            tx.execute(
                "UPDATE goals SET title = $1, updated_at = now() WHERE id = $2",
                &[&t, &id],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(b) = body {
            tx.execute(
                "UPDATE goals SET body = $1, updated_at = now() WHERE id = $2",
                &[&b, &id],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(s) = status {
            if s == "open" || s == "closed" {
                tx.execute(
                    "UPDATE goals SET status = $1, updated_at = now() WHERE id = $2",
                    &[&s, &id],
                )
                .await
                .map_err(db::map_err)?;
            }
        }
        let exists = tx
            .query_opt("SELECT 1 FROM goals WHERE id = $1", &[&id])
            .await
            .map_err(db::map_err)?;
        if exists.is_none() {
            return Ok(false);
        }
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "goal_edit",
            &format!("{{\"goal\":{id}}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(true)
    }

    /// Удаление цели: затронутый ряд обязателен, журнал в той же транзакции.
    pub async fn delete_goal(&self, id: i64) -> UsecaseResult<bool> {
        let mut client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute("DELETE FROM goals WHERE id = $1", &[&id])
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Ok(false);
        }
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "goal_delete",
            &format!("{{\"goal\":{id}}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(true)
    }
}

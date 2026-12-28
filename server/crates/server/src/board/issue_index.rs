//! IssueIndexSource поверх PostgreSQL (#1531, uwuwu#3297): метки задач без
//! тел, дайджесты только изменившихся задач, непроиндексированные
//! комментарии. Вынесено из fields_goals.rs (лимит размера файла).

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use uwuwu_usecase::{IssueCommentDigest, IssueDigest, IssueIndexSource, IssueStamp, UsecaseResult};

#[async_trait]
impl IssueIndexSource for PostgresBoard {
    /// Метки без тел (uwuwu#3297): 400 строк heap без detoast statement/result.
    async fn recent_issue_stamps(&self, limit: usize) -> UsecaseResult<Vec<IssueStamp>> {
        let client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number, (extract(epoch FROM updated_at) * 1000000)::bigint FROM tasks \
                 ORDER BY number DESC LIMIT $1",
                &[&(limit as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| IssueStamp {
                number: r.get::<_, i64>(0) as u64,
                updated_at_us: r.get(1),
            })
            .collect())
    }

    /// Тела только названных задач (uwuwu#3297): изменившиеся с прошлого тика.
    async fn recent_issues(
        &self,
        limit: usize,
        numbers: &[u64],
    ) -> UsecaseResult<Vec<IssueDigest>> {
        if numbers.is_empty() {
            return Ok(Vec::new());
        }
        let numbers: Vec<i64> = numbers.iter().map(|n| *n as i64).collect();
        let client = crate::db::checkout(self.pool(), "board.fields_goals")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number, title, statement, result FROM tasks \
                 WHERE number = ANY($1) ORDER BY number DESC LIMIT $2",
                &[&numbers, &(limit as i64)],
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

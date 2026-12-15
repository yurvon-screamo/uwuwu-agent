//! Записывающие методы TaskBoardRepo поверх PostgreSQL (#1531): тела вынесены
//! из repo.rs под гейт размеров; трейтовый метод делегирует сюда.

use super::{event, family_slot, not_found, PostgresBoard};
use crate::db;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot};
use uwuwu_usecase::{PostedComment, TaskBoardRepo, UsecaseError, UsecaseResult};

impl PostgresBoard {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn w_set_board_cells(
        &self,
        _board: &str,
        number: u64,
        priority: Option<&str>,
        automerge: Option<bool>,
        direct: Option<bool>,
        depth: Option<&str>,
        complexity: Option<&str>,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_write")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let exists = tx
            .query_opt("SELECT 1 FROM tasks WHERE number = $1", &[&(number as i64)])
            .await
            .map_err(db::map_err)?;
        if exists.is_none() {
            return Err(not_found(number));
        }
        if let Some(p) = priority {
            let name = uwuwu_usecase::priority_name(uwuwu_usecase::parse_priority(p));
            tx.execute(
                "UPDATE tasks SET priority = $1, updated_at = now() WHERE number = $2",
                &[&name, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(a) = automerge {
            tx.execute(
                "UPDATE tasks SET automerge = $1, updated_at = now() WHERE number = $2",
                &[&a, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(d) = direct {
            tx.execute(
                "UPDATE tasks SET direct = $1, updated_at = now() WHERE number = $2",
                &[&d, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(d) = depth {
            let name = uwuwu_usecase::depth_name(uwuwu_usecase::parse_depth(d));
            tx.execute(
                "UPDATE tasks SET depth = $1, updated_at = now() WHERE number = $2",
                &[&name, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(c) = complexity {
            let name = uwuwu_usecase::complexity_name(uwuwu_usecase::parse_complexity(c));
            tx.execute(
                "UPDATE tasks SET complexity = $1, updated_at = now() WHERE number = $2",
                &[&name, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        }
        event(&tx, Some(number as i64), "edit_fields", "{}").await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(())
    }

    pub(crate) async fn w_clear_session(
        &self,
        _board: &str,
        number: u64,
        slot: Slot,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_write")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        tx.execute(
            "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
            &[
                &(number as i64),
                &uwuwu_usecase::slot_key(family_slot(slot)),
            ],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number as i64), "clear_session", "{}").await?;
        self.commit_wake(tx).await?;
        Ok(())
    }

    pub(crate) async fn w_post_comment(
        &self,
        number: u64,
        body: &str,
    ) -> UsecaseResult<PostedComment> {
        if body.trim().is_empty() {
            return Err(UsecaseError::Board(
                "postgres board: пустой комментарий отклонён".into(),
            ));
        }
        let mut client = crate::db::checkout(&self.pool, "board.repo_write")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let node_id = format!("task-comment-{}", uuid::Uuid::new_v4());
        // #2605 S3: scoped-актор контура (тик — «tick»), а не литерал
        // «agent»: без скоупа current_actor() даёт прежний дефолт.
        let actor_kind = super::current_actor();
        let row = tx
            .query_one(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) \
             VALUES ($1, $2, $3, $4) RETURNING id",
                &[&node_id, &(number as i64), &actor_kind, &body],
            )
            .await
            .map_err(db::map_err)?;
        let id: i64 = row.get("id");
        event(
            &tx,
            Some(number as i64),
            "comment",
            &format!("{{\"comment\":{}}}", id),
        )
        .await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(PostedComment {
            node_id,
            database_id: Some(id as u64),
            html_url: String::new(),
            channel: uwuwu_usecase::CommentChannel::System,
        })
    }

    pub(crate) async fn w_issue_html_url(&self, _number: u64) -> Option<String> {
        None
    }

    pub(crate) async fn w_close_issue(&self, number: u64) -> UsecaseResult<()> {
        self.close_issue_ext(number, false).await
    }

    pub(crate) async fn w_set_session(
        &self,
        _board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<()> {
        let s = SessionRef::parse(session)
            .ok_or_else(|| UsecaseError::Board("postgres board: session не ses_…".into()))?;
        let mut client = crate::db::checkout(&self.pool, "board.repo_write")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        tx.execute(
            "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
            &[
                &(number as i64),
                &uwuwu_usecase::slot_key(family_slot(slot)),
            ],
        )
        .await
        .map_err(db::map_err)?;
        tx.execute(
            "INSERT INTO task_sessions (number, slot, session_id) VALUES ($1, $2, $3)",
            &[
                &(number as i64),
                &uwuwu_usecase::slot_key(family_slot(slot)),
                &s.as_str().to_string(),
            ],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number as i64), "claim", "{}").await?;
        self.commit_wake(tx).await?;
        Ok(())
    }

    pub(crate) async fn w_set_branch(
        &self,
        _board: &str,
        number: u64,
        branch: &BranchName,
    ) -> UsecaseResult<()> {
        self.update_col(number, "branch", Some(branch.as_str()), "edit_fields")
            .await
    }

    pub(crate) async fn w_set_pr(
        &self,
        _board: &str,
        number: u64,
        pr_url: &PrUrl,
    ) -> UsecaseResult<()> {
        let row = self
            .task_row(number)
            .await?
            .ok_or_else(|| not_found(number))?;
        let branch: Option<String> = row.get("branch");
        if branch.is_none() {
            return Err(UsecaseError::Board(
                "postgres board: a PR without a branch: the Branch cell first".into(),
            ));
        }
        self.update_col(number, "pr_url", Some(pr_url.as_str()), "edit_fields")
            .await
    }
}

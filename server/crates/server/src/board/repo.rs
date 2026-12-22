//! TaskBoardRepo поверх PostgreSQL (#1531): тонкие делегирования в
//! repo_read.rs (чтения) и repo_write.rs (записи) — тела методов там,
//! гейт размеров 200/100 держит этот файл тонким.

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use uwuwu_domain::{BranchName, PrUrl, Slot, Status, Task, TaskFields};
use uwuwu_usecase::{
    BodyEdits, CommentRef, IssueView, PostedComment, RowRef, SessionOwner, StatusDelivery,
    TaskBoardRepo, UsecaseResult,
};
const COLS: &str = "number, project, title, status, kind, priority, complexity, automerge, direct, depth, (extract(epoch from closed_at)*1000)::bigint AS closed_ms, branch, pr_url, prev_status";

#[async_trait]
impl TaskBoardRepo for PostgresBoard {
    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        self.w_read_board(board).await
    }

    async fn rows_with_number(&self, board: &str, number: u64) -> UsecaseResult<Vec<RowRef>> {
        self.w_rows_with_number(board, number).await
    }

    async fn set_status(
        &self,
        board: &str,
        number: u64,
        status: Status,
    ) -> UsecaseResult<StatusDelivery> {
        self.w_set_status(board, number, status).await
    }

    async fn row_status(&self, board: &str, number: u64) -> UsecaseResult<Option<Status>> {
        self.w_row_status(board, number).await
    }

    async fn row_exists(&self, board: &str, number: u64) -> UsecaseResult<bool> {
        self.w_row_exists(board, number).await
    }

    async fn set_session(
        &self,
        _board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<()> {
        self.w_set_session(_board, number, slot, session).await
    }

    async fn set_branch(
        &self,
        _board: &str,
        number: u64,
        branch: &BranchName,
    ) -> UsecaseResult<()> {
        self.w_set_branch(_board, number, branch).await
    }

    async fn set_pr(&self, _board: &str, number: u64, pr_url: &PrUrl) -> UsecaseResult<()> {
        self.w_set_pr(_board, number, pr_url).await
    }

    async fn set_board_cells(
        &self,
        _board: &str,
        number: u64,
        priority: Option<&str>,
        automerge: Option<bool>,
        direct: Option<bool>,
        depth: Option<&str>,
        complexity: Option<&str>,
    ) -> UsecaseResult<()> {
        self.w_set_board_cells(
            _board, number, priority, automerge, direct, depth, complexity,
        )
        .await
    }

    async fn clear_session(&self, _board: &str, number: u64, slot: Slot) -> UsecaseResult<()> {
        self.w_clear_session(_board, number, slot).await
    }

    async fn session_owner_by_id_or_prefix(
        &self,
        session: &str,
    ) -> UsecaseResult<Vec<SessionOwner>> {
        self.w_session_owner_by_id_or_prefix(session).await
    }

    async fn post_comment(&self, number: u64, body: &str) -> UsecaseResult<PostedComment> {
        self.w_post_comment(number, body).await
    }

    async fn post_comment_in_channel(
        &self,
        number: u64,
        body: &str,
        channel: uwuwu_usecase::CommentChannel,
        actor: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.w_post_comment_channel(number, body, channel, actor, None, None)
            .await
    }

    async fn post_comment_authored(
        &self,
        number: u64,
        body: &str,
        channel: uwuwu_usecase::CommentChannel,
        author: Option<&uwuwu_usecase::CommentAuthor>,
    ) -> UsecaseResult<PostedComment> {
        self.w_post_comment_channel(
            number,
            body,
            channel,
            author.map(|a| a.kind.as_str()),
            author.and_then(|a| a.actor_ref.as_deref()),
            author.and_then(|a| a.identity.as_deref()),
        )
        .await
    }

    async fn comments_window_channel(
        &self,
        number: u64,
        offset: usize,
        limit: usize,
        channel: uwuwu_usecase::CommentChannel,
    ) -> UsecaseResult<uwuwu_usecase::CommentsWindow> {
        self.w_comments_window_channel(number, offset, limit, channel)
            .await
    }

    async fn issue_html_url(&self, number: u64) -> Option<String> {
        self.w_issue_html_url(number).await
    }

    async fn close_issue(&self, number: u64) -> UsecaseResult<()> {
        self.w_close_issue(number).await
    }

    async fn read_issue(&self, _board: &str, number: u64) -> UsecaseResult<IssueView> {
        self.w_read_issue(_board, number).await
    }

    /// Проба доставки ветки (#2610): тот же Arc, что судит PG-зеркало
    /// override/restore (main ставит один раз на обе роли).
    fn delivery_probe(
        &self,
        _board: &str,
    ) -> Option<std::sync::Arc<dyn uwuwu_usecase::BranchDeliveryProbe>> {
        self.delivery_probe_arc()
    }

    async fn issue_fields(&self, number: u64) -> UsecaseResult<TaskFields> {
        self.w_issue_fields(number).await
    }

    async fn create_issue(
        &self,
        board: &str,
        project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64> {
        self.w_create_issue(board, project, title, body, kind_name)
            .await
    }

    async fn set_issue_type(&self, number: u64, kind_name: &str) -> UsecaseResult<()> {
        self.w_set_issue_type(number, kind_name).await
    }

    async fn rename_issue(&self, number: u64, title: &str) -> UsecaseResult<()> {
        self.w_rename_issue(number, title).await
    }

    async fn patch_cells(
        &self,
        number: u64,
        mutate: uwuwu_usecase::FmMutator,
    ) -> UsecaseResult<()> {
        self.w_patch_cells(number, mutate).await
    }

    async fn close_issue_ext(&self, number: u64, _not_planned: bool) -> UsecaseResult<()> {
        self.w_close_issue_ext(number, _not_planned).await
    }

    async fn archive_row(&self, _board: &str, _number: u64) -> UsecaseResult<()> {
        self.w_archive_row(_board, _number).await
    }

    async fn issues_with_title(&self, title: &str) -> UsecaseResult<Vec<u64>> {
        self.w_issues_with_title(title).await
    }

    async fn replace_body(&self, number: u64, body_md: &str) -> UsecaseResult<()> {
        self.w_replace_body(number, body_md).await
    }

    async fn latest_comments(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        self.w_latest_comments(number).await
    }

    async fn body_edits(
        &self,
        number: u64,
        after_ms: u64,
        limit: usize,
    ) -> UsecaseResult<BodyEdits> {
        self.w_body_edits(number, after_ms, limit).await
    }

    async fn body_first_edits(
        &self,
        board: &str,
        numbers: &[u64],
    ) -> UsecaseResult<std::collections::BTreeMap<u64, u64>> {
        self.w_body_first_edits(board, numbers).await
    }
}

impl PostgresBoard {
    pub(crate) async fn task_row(&self, number: u64) -> UsecaseResult<Option<tokio_postgres::Row>> {
        let client = crate::db::checkout(self.pool(), "board.repo")
            .await
            .map_err(db::map_err)?;
        client
            .query_opt(
                &format!("SELECT {COLS}, statement, result FROM tasks WHERE number = $1"),
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)
    }

    pub(crate) async fn comments_of(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        let client = crate::db::checkout(self.pool(), "board.repo")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT id, node_id, actor_kind, actor_ref, channel, (extract(epoch from created_at)*1000)::bigint AS created_at, body \
                 FROM task_comments WHERE number = $1 ORDER BY id",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| CommentRef {
                actor_kind: r.get("actor_kind"),
                actor_ref: r.get("actor_ref"),
                channel: uwuwu_usecase::parse_channel(r.get::<_, String>("channel").as_str()),
                id: r.get("node_id"),
                database_id: Some(r.get::<_, i64>("id") as u64),
                created_ms: super::ms_of(r, "created_at"),
                body: r.get("body"),
            })
            .collect())
    }
}

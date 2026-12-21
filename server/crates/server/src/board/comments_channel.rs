//! Каналы комментариев поверх PG (#2399): запись в явный канал и
//! окно ленты по каналу одним SQL-запросом.

use super::{event, PostgresBoard};
use crate::db;
use uwuwu_usecase::{
    channel_name, CommentChannel, CommentRef, CommentsWindow, PostedComment, UsecaseError,
    UsecaseResult,
};

impl PostgresBoard {
    /// Коммент в явный канал: actor_kind — переданный писателем актор
    /// роли сессии (#2546), иначе scoped-актор контура (MCP без скоупа
    /// и без сессии — `agent`, как прежде), канал — аргумент.
    pub(crate) async fn w_post_comment_channel(
        &self,
        number: u64,
        body: &str,
        channel: CommentChannel,
        actor: Option<&str>,
        actor_ref: Option<&str>,
        author_identity: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        if body.trim().is_empty() {
            return Err(UsecaseError::Board(
                "postgres board: пустой комментарий отклонён".into(),
            ));
        }
        let mut client = crate::db::checkout(&self.pool, "board.comments_channel")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let node_id = format!("task-comment-{}", uuid::Uuid::new_v4());
        let actor_kind = actor
            .map(str::to_string)
            .unwrap_or_else(super::current_actor);
        let row = tx
            .query_one(
                "INSERT INTO task_comments (node_id, number, actor_kind, actor_ref, channel, body, author_identity) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
                &[
                    &node_id,
                    &(number as i64),
                    &actor_kind,
                    &actor_ref,
                    &channel_name(channel).to_string(),
                    &body,
                    &author_identity,
                ],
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
            channel,
        })
    }

    /// Окно по каналу от свежего края (#2399 UC-4): offset новейших
    /// канала пропускается, берутся ещё limit; total — число канала.
    pub(crate) async fn w_comments_window_channel(
        &self,
        number: u64,
        offset: usize,
        limit: usize,
        channel: CommentChannel,
    ) -> UsecaseResult<CommentsWindow> {
        let client = crate::db::checkout(&self.pool, "board.comments_channel")
            .await
            .map_err(db::map_err)?;
        let name = channel_name(channel);
        let total_row = client
            .query_one(
                "SELECT count(*) AS n FROM task_comments WHERE number = $1 AND channel = $2",
                &[&(number as i64), &name],
            )
            .await
            .map_err(db::map_err)?;
        let total = total_row.get::<_, i64>("n") as usize;
        let rows = client
            .query(
                "SELECT id, node_id, actor_kind, actor_ref, channel, \
                 (extract(epoch from created_at)*1000)::bigint AS created_at, body \
                 FROM task_comments WHERE number = $1 AND channel = $2 \
                 ORDER BY id DESC LIMIT $3 OFFSET $4",
                &[&(number as i64), &name, &(limit as i64), &(offset as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let mut comments: Vec<CommentRef> = rows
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
            .collect();
        comments.reverse();
        Ok(CommentsWindow { comments, total })
    }
}

//! TaskBoardRepo поверх PostgreSQL (#1531, срез С2): семантика MemoryHub,
//! носитель — таблицы V3, подтверждение — коммит транзакции.

use super::{event, family_slot, fields_of, ms_of, not_found, row_to_task, PostgresBoard};
use crate::db;
use async_trait::async_trait;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot, Status, Task, TaskFields};
use uwuwu_usecase::{
    BodyEdit, BodyEdits, CommentRef, IssueView, PostedComment, RowRef, StatusDelivery,
    TaskBoardRepo, UsecaseError, UsecaseResult,
};

const COLS: &str = "number, project, title, status, kind, priority, complexity, \
                    automerge, direct, depth, (extract(epoch from closed_at)*1000)::bigint AS closed_ms";

impl PostgresBoard {
    async fn task_row(&self, number: u64) -> UsecaseResult<Option<tokio_postgres::Row>> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        client
            .query_opt(
                &format!("SELECT {COLS}, branch, pr_url, body FROM tasks WHERE number = $1"),
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)
    }

    async fn comments_of(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT id, node_id, (extract(epoch from created_at)*1000)::bigint AS created_at, body FROM task_comments \
                 WHERE number = $1 ORDER BY id",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| CommentRef {
                id: r.get("node_id"),
                database_id: Some(r.get::<_, i64>("id") as u64),
                created_ms: ms_of(r, "created_at"),
                body: r.get("body"),
            })
            .collect())
    }
}

#[async_trait]
impl TaskBoardRepo for PostgresBoard {
    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        let project = self.project_of(board);
        let rows = match &project {
            Some(p) => client
                .query(
                    &format!("SELECT {COLS} FROM tasks WHERE project = $1 ORDER BY number"),
                    &[p],
                )
                .await
                .map_err(db::map_err)?,
            None => client
                .query(&format!("SELECT {COLS} FROM tasks ORDER BY number"), &[])
                .await
                .map_err(db::map_err)?,
        };
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let mut task = row_to_task(r);
            let f = fields_of(&client, task.number()).await?;
            task.apply_fields(f);
            out.push(task);
        }
        Ok(out)
    }

    async fn rows_with_number(&self, board: &str, number: u64) -> UsecaseResult<Vec<RowRef>> {
        let project = self.project_of(board);
        let client = self.pool.get().await.map_err(db::map_err)?;
        let rows = match &project {
            Some(p) => client
                .query(
                    "SELECT number, title, status FROM tasks WHERE number = $1 AND project = $2",
                    &[&(number as i64), p],
                )
                .await
                .map_err(db::map_err)?,
            None => client
                .query(
                    "SELECT number, title, status FROM tasks WHERE number = $1",
                    &[&(number as i64)],
                )
                .await
                .map_err(db::map_err)?,
        };
        Ok(rows
            .iter()
            .map(|r| RowRef {
                item_id: String::new(),
                number: r.get::<_, i64>("number") as u64,
                title: r.get("title"),
                status: uwuwu_usecase::parse_status(&r.get::<_, String>("status")),
                repo: String::new(),
            })
            .collect())
    }

    async fn set_status(
        &self,
        board: &str,
        number: u64,
        status: Status,
    ) -> UsecaseResult<StatusDelivery> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let name = uwuwu_usecase::status_name(status);
        let project = self.project_of(board);
        let updated = match &project {
            Some(p) => tx
                .execute(
                    "UPDATE tasks SET status = $1, updated_at = now() \
                     WHERE number = $2 AND project = $3",
                    &[&name, &(number as i64), p],
                )
                .await
                .map_err(db::map_err)?,
            None => tx
                .execute(
                    "UPDATE tasks SET status = $1, updated_at = now() WHERE number = $2",
                    &[&name, &(number as i64)],
                )
                .await
                .map_err(db::map_err)?,
        };
        if updated == 0 {
            return Err(not_found(number));
        }
        event(
            &tx,
            Some(number as i64),
            "set_status",
            &format!("{{\"status\":{:?}}}", name),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(StatusDelivery::Confirmed {
            actual: name.to_string(),
        })
    }

    async fn row_status(&self, board: &str, number: u64) -> UsecaseResult<Option<Status>> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        let project = self.project_of(board);
        let row = match &project {
            Some(p) => client
                .query_opt(
                    "SELECT status, (closed_at IS NOT NULL) AS is_closed FROM tasks WHERE number = $1 AND project = $2",
                    &[&(number as i64), p],
                )
                .await
                .map_err(db::map_err)?,
            None => client
                .query_opt(
                    "SELECT status, (closed_at IS NOT NULL) AS is_closed FROM tasks WHERE number = $1",
                    &[&(number as i64)],
                )
                .await
                .map_err(db::map_err)?,
        };
        Ok(row.map(|r| {
            if r.get::<_, bool>("is_closed") {
                Status::Done
            } else {
                uwuwu_usecase::parse_status(&r.get::<_, String>("status"))
            }
        }))
    }

    async fn row_exists(&self, board: &str, number: u64) -> UsecaseResult<bool> {
        Ok(self.row_status(board, number).await?.is_some()
            || self.task_row(number).await?.is_some_and(|r| {
                let p: String = r.get("project");
                self.project_of(board).is_none_or(|bp| bp == p)
            }))
    }

    async fn set_session(
        &self,
        _board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<()> {
        let s = SessionRef::parse(session)
            .ok_or_else(|| UsecaseError::Board("postgres board: session не ses_…".into()))?;
        let mut client = self.pool.get().await.map_err(db::map_err)?;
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
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn set_branch(
        &self,
        _board: &str,
        number: u64,
        branch: &BranchName,
    ) -> UsecaseResult<()> {
        self.update_col(number, "branch", Some(branch.as_str()), "edit_fields")
            .await
    }

    async fn set_pr(&self, _board: &str, number: u64, pr_url: &PrUrl) -> UsecaseResult<()> {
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

    #[allow(clippy::too_many_arguments)]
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
        let mut client = self.pool.get().await.map_err(db::map_err)?;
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
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn clear_session(&self, _board: &str, number: u64, slot: Slot) -> UsecaseResult<()> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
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
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn post_comment(&self, number: u64, body: &str) -> UsecaseResult<PostedComment> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let node_id = format!("task-comment-{}", uuid::Uuid::new_v4());
        let row = tx
            .query_one(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) \
                 VALUES ($1, $2, 'agent', $3) RETURNING id",
                &[&node_id, &(number as i64), &body],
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
        tx.commit().await.map_err(db::map_err)?;
        Ok(PostedComment {
            node_id,
            database_id: Some(id as u64),
            html_url: format!("https://uwuwu.invalid/tasks/{number}#comment-{id}"),
        })
    }

    async fn issue_html_url(&self, number: u64) -> Option<String> {
        Some(format!("https://uwuwu.invalid/tasks/{number}"))
    }

    async fn close_issue(&self, number: u64) -> UsecaseResult<()> {
        self.close_issue_ext(number, false).await
    }

    async fn read_issue(&self, _board: &str, number: u64) -> UsecaseResult<IssueView> {
        let row = self
            .task_row(number)
            .await?
            .ok_or_else(|| not_found(number))?;
        let mut task = row_to_task(&row);
        let client = self.pool.get().await.map_err(db::map_err)?;
        task.apply_fields(fields_of(&client, number).await?);
        let body: String = row.get("body");
        let comments = self.comments_of(number).await?;
        let comments_total = comments.len();
        Ok(IssueView {
            task,
            body,
            comments,
            comments_total: Some(comments_total),
        })
    }

    async fn issue_fields(&self, number: u64) -> UsecaseResult<TaskFields> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        fields_of(&client, number).await
    }

    async fn create_issue(
        &self,
        board: &str,
        project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64> {
        let project_name = if !project.is_empty() {
            project.to_string()
        } else {
            self.project_of(board).unwrap_or_else(|| board.to_string())
        };
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let dup = tx
            .query_opt(
                "SELECT number FROM tasks WHERE project = $1 AND title = $2 AND status <> 'Deleted'",
                &[&project_name, &title],
            )
            .await
            .map_err(db::map_err)?;
        if let Some(d) = dup {
            return Err(UsecaseError::Board(format!(
                "postgres board: title «{title}» already taken by #{} — duplicates forbidden",
                d.get::<_, i64>("number")
            )));
        }
        let row = tx
            .query_one("SELECT nextval('tasks_number_seq') AS n", &[])
            .await
            .map_err(db::map_err)?;
        let number: i64 = row.get("n");
        let kind = kind_name
            .and_then(uwuwu_usecase::parse_task_type)
            .map(|k| uwuwu_usecase::task_type_name(k).to_string());
        tx.execute(
            "INSERT INTO tasks (number, project, title, status, kind, body) \
             VALUES ($1, $2, $3, 'Analys', $4, $5)",
            &[&number, &project_name, &title, &kind, &body],
        )
        .await
        .map_err(db::map_err)?;
        tx.execute(
            "INSERT INTO task_body_revisions (number, editor, content) VALUES ($1, '', $2)",
            &[&number, &body],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number), "create", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(number as u64)
    }

    async fn set_issue_type(&self, number: u64, kind_name: &str) -> UsecaseResult<()> {
        let kind = uwuwu_usecase::parse_task_type(kind_name).ok_or_else(|| {
            UsecaseError::Board(format!("postgres board: тип «{kind_name}» вне словаря"))
        })?;
        let name = uwuwu_usecase::task_type_name(kind);
        self.update_col(number, "kind", Some(name), "edit_fields")
            .await
    }

    async fn rename_issue(&self, number: u64, title: &str) -> UsecaseResult<()> {
        self.update_col(number, "title", Some(title), "edit_fields")
            .await
    }

    async fn patch_cells(
        &self,
        number: u64,
        mutate: uwuwu_usecase::FmMutator,
    ) -> UsecaseResult<()> {
        let mut map: std::collections::BTreeMap<String, String> = Default::default();
        if let Some(b) = self
            .issue_fields(number)
            .await?
            .branch()
            .map(|b| b.as_str().to_string())
        {
            map.insert("branch".into(), b);
        }
        mutate(&mut map);
        if let Some(v) = map.get("branch") {
            if let Some(b) = BranchName::parse(v) {
                self.set_branch("", number, &b).await?;
            }
        }
        if let Some(v) = map.get("pr") {
            if let Some(p) = PrUrl::parse(v) {
                let _ = self.set_pr("", number, &p).await;
            }
        }
        Ok(())
    }

    async fn close_issue_ext(&self, number: u64, _not_planned: bool) -> UsecaseResult<()> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute(
                "UPDATE tasks SET status = 'Done', closed_at = COALESCE(closed_at, now()), \
                 updated_at = now() WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(not_found(number));
        }
        event(&tx, Some(number as i64), "close", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn archive_row(&self, _board: &str, _number: u64) -> UsecaseResult<()> {
        // холодный ящик убран с носителем (#1531): история строке не мешает
        Ok(())
    }

    async fn issues_with_title(&self, title: &str) -> UsecaseResult<Vec<u64>> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number FROM tasks WHERE title = $1 ORDER BY number",
                &[&title],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| r.get::<_, i64>("number") as u64)
            .collect())
    }

    async fn replace_body(&self, number: u64, body_md: &str) -> UsecaseResult<()> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute(
                "UPDATE tasks SET body = $1, updated_at = now() WHERE number = $2",
                &[&body_md, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(not_found(number));
        }
        tx.execute(
            "INSERT INTO task_body_revisions (number, editor, content) VALUES ($1, '', $2)",
            &[&(number as i64), &body_md],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number as i64), "body_replace", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn latest_comments(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        self.comments_of(number).await
    }

    async fn body_edits(
        &self,
        number: u64,
        after_ms: u64,
        limit: usize,
    ) -> UsecaseResult<BodyEdits> {
        let client = self.pool.get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT (extract(epoch from created_at)*1000)::bigint AS created_at, editor, content FROM task_body_revisions \
                 WHERE number = $1 ORDER BY id DESC",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let all: Vec<BodyEdit> = rows
            .iter()
            .map(|r| BodyEdit {
                edited_ms: ms_of(r, "created_at"),
                editor: r.get("editor"),
                after_body: r.get("content"),
            })
            .collect();
        let mut filtered: Vec<BodyEdit> = Vec::new();
        let mut predecessor: Option<BodyEdit> = None;
        for edit in all {
            if edit.edited_ms > after_ms {
                filtered.push(edit);
            } else {
                predecessor = Some(edit);
                break;
            }
        }
        let total = filtered.len();
        let shown = total.min(limit);
        let predecessor = filtered.get(shown).cloned().or(predecessor);
        Ok(BodyEdits {
            total,
            edits: filtered[..shown].to_vec(),
            predecessor,
        })
    }
}

impl PostgresBoard {
    /// Одно-колоночная правка с журналом (колонки — только литералы кода).
    pub async fn update_col(
        &self,
        number: u64,
        col: &str,
        value: Option<&str>,
        op: &str,
    ) -> UsecaseResult<()> {
        let mut client = self.pool.get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let sql = format!("UPDATE tasks SET {col} = $1, updated_at = now() WHERE number = $2");
        let n = tx
            .execute(&sql, &[&value, &(number as i64)])
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(not_found(number));
        }
        event(&tx, Some(number as i64), op, "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }
}

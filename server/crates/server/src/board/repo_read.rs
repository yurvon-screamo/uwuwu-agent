//! Читающие методы TaskBoardRepo поверх PostgreSQL (#1531): тела вынесены
//! из repo.rs под гейт размеров; трейтовый метод делегирует сюда.

use super::{event, fields_of, fields_of_many, not_found, row_to_task, PostgresBoard};
use crate::db;
use uwuwu_domain::{Status, Task, TaskFields};
use uwuwu_usecase::{CommentRef, IssueView, RowRef, StatusDelivery, TaskBoardRepo, UsecaseResult};

const COLS: &str = "number, project, title, status, kind, priority, complexity, automerge, direct, depth, (extract(epoch from closed_at)*1000)::bigint AS closed_ms, branch, pr_url, prev_status";

impl PostgresBoard {
    pub(crate) async fn w_read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        let client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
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
        let mut tasks: Vec<Task> = rows.iter().map(row_to_task).collect();
        let numbered: Vec<(u64, tokio_postgres::Row)> = tasks
            .iter()
            .zip(rows.iter())
            .map(|(t, r)| (t.number(), r.clone()))
            .collect();
        let all_fields = fields_of_many(&client, &numbered).await?;
        for (task, f) in tasks.iter_mut().zip(all_fields) {
            task.apply_fields(f);
        }
        Ok(tasks)
    }

    pub(crate) async fn w_rows_with_number(
        &self,
        board: &str,
        number: u64,
    ) -> UsecaseResult<Vec<RowRef>> {
        let project = self.project_of(board);
        let client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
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

    pub(crate) async fn w_set_status(
        &self,
        board: &str,
        number: u64,
        status: Status,
    ) -> UsecaseResult<StatusDelivery> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let name = uwuwu_usecase::status_name(status);
        let project = self.project_of(board);
        let updated = match &project {
            Some(p) => tx
                .execute(
                    "UPDATE tasks SET status = $1, prev_status = CASE WHEN $1 = 'Needs attention' THEN status WHEN status = 'Needs attention' THEN NULL ELSE prev_status END, closed_at = CASE WHEN $1 = 'Done' THEN COALESCE(closed_at, now()) ELSE NULL END, updated_at = now() \
                 WHERE number = $2 AND project = $3",
                    &[&name, &(number as i64), p],
                )
                .await
                .map_err(db::map_err)?,
            None => tx
                .execute(
                    "UPDATE tasks SET status = $1, prev_status = CASE WHEN $1 = 'Needs attention' THEN status WHEN status = 'Needs attention' THEN NULL ELSE prev_status END, closed_at = CASE WHEN $1 = 'Done' THEN COALESCE(closed_at, now()) ELSE NULL END, updated_at = now() WHERE number = $2",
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
        let analys = matches!(status, Status::Analys | Status::ReviewAnalys);
        self.commit_wake_analys(tx, analys).await?;
        Ok(StatusDelivery::Confirmed {
            actual: name.to_string(),
        })
    }

    pub(crate) async fn w_row_status(
        &self,
        board: &str,
        number: u64,
    ) -> UsecaseResult<Option<Status>> {
        let client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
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
            // Канонична колонка status (#2495); warn — страховка
            // до-миграционного окна (на V14+ расхождение гасит CHECK).
            let column = uwuwu_usecase::parse_status(&r.get::<_, String>("status"));
            let closed = r.get::<_, bool>("is_closed");
            if closed != (column == Status::Done) {
                tracing::warn!(
                    event = "board.status_divergent",
                    number,
                    column = %uwuwu_usecase::status_name(column),
                    closed,
                    "колонка status расходится с closed_at; канонична колонка"
                );
            }
            column
        }))
    }

    pub(crate) async fn w_row_exists(&self, board: &str, number: u64) -> UsecaseResult<bool> {
        Ok(self.row_status(board, number).await?.is_some()
            || self.task_row(number).await?.is_some_and(|r| {
                let p: String = r.get("project");
                self.project_of(board).is_none_or(|bp| bp == p)
            }))
    }

    pub(crate) async fn w_read_issue(&self, _board: &str, number: u64) -> UsecaseResult<IssueView> {
        let row = self
            .task_row(number)
            .await?
            .ok_or_else(|| not_found(number))?;
        let mut task = row_to_task(&row);
        let client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
        task.apply_fields(fields_of(&client, number).await?);
        let statement: String = row.get("statement");
        let result: String = row.get("result");
        let body = uwuwu_domain::compose_body(&statement, &result);
        let comments = self.comments_of(number).await?;
        let comments_total = comments.len();
        Ok(IssueView {
            task,
            body,
            statement,
            result,
            comments,
            comments_total: Some(comments_total),
        })
    }

    pub(crate) async fn w_issue_fields(&self, number: u64) -> UsecaseResult<TaskFields> {
        let client = crate::db::checkout(&self.pool, "board.repo_read")
            .await
            .map_err(db::map_err)?;
        fields_of(&client, number).await
    }

    pub(crate) async fn w_latest_comments(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        self.comments_of(number).await
    }
}

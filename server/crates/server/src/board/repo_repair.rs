//! Ремонтный набор адаптера и колоночные правки (#1531 ревью High-2):
//! транзакции с журналом событий и актором вызывающего.

use super::{event, event_as, not_found, PostgresBoard, Repair};
use crate::db;
use uwuwu_domain::Status;
use uwuwu_usecase::{PostedComment, UsecaseResult};

impl PostgresBoard {
    /// Комментарий с явным актором (REST-владелец / system-причины): одна
    /// транзакция вставка+журнал, без второго UPDATE постфактум.
    pub async fn post_comment_as(
        &self,
        number: u64,
        body: &str,
        actor_kind: &str,
        reply_to: Option<i64>,
    ) -> UsecaseResult<PostedComment> {
        self.post_comment_as_channel(number, body, actor_kind, reply_to, None)
            .await
    }

    /// Комментарий с явным актором и каналом (#2399): канал ответа —
    /// канал цели reply (тред не переезжает); без reply — явный канал
    /// или вывод по актору.
    pub async fn post_comment_as_channel(
        &self,
        number: u64,
        body: &str,
        actor_kind: &str,
        reply_to: Option<i64>,
        channel: Option<uwuwu_usecase::CommentChannel>,
    ) -> UsecaseResult<PostedComment> {
        if body.trim().is_empty() {
            return Err(uwuwu_usecase::UsecaseError::Board(
                "postgres board: пустой комментарий отклонён".into(),
            ));
        }
        let mut client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        // Приоритет канала един с MCP-путём (#2399 ревью): явный >
        // канал цели ответа > вывод по актору. Явный канал интерфейса
        // форма считает сама (цель ответа), расхождения нет.
        let mut reply_channel = None;
        if let Some(rid) = reply_to {
            let owner_row = tx
                .query_opt(
                    "SELECT number, channel FROM task_comments WHERE id = $1",
                    &[&rid],
                )
                .await
                .map_err(db::map_err)?;
            match owner_row {
                Some(r) if r.get::<_, i64>("number") == number as i64 => {
                    reply_channel = Some(uwuwu_usecase::parse_channel(
                        r.get::<_, String>("channel").as_str(),
                    ));
                }
                _ => {
                    return Err(uwuwu_usecase::UsecaseError::Board(format!(
                        "reply_to #{rid} не принадлежит задаче #{number}"
                    )))
                }
            }
        }
        let effective = channel
            .or(reply_channel)
            .unwrap_or_else(|| uwuwu_usecase::channel_of_actor_kind(actor_kind));
        let node_id = format!("task-comment-{}", uuid::Uuid::new_v4());
        let row = tx
            .query_one(
                "INSERT INTO task_comments (node_id, number, actor_kind, channel, body, reply_to)                  VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
                &[
                    &node_id,
                    &(number as i64),
                    &actor_kind,
                    &uwuwu_usecase::channel_name(effective).to_string(),
                    &body,
                    &reply_to,
                ],
            )
            .await
            .map_err(db::map_err)?;
        let id: i64 = row.get("id");
        event_as(
            &tx,
            Some(number as i64),
            actor_kind,
            None,
            "comment",
            &format!("{{\"comment\":{id}}}"),
        )
        .await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(PostedComment {
            node_id,
            database_id: Some(id as u64),
            html_url: String::new(),
            channel: effective,
        })
    }

    /// Текущий статус строки для гардов ремонтного набора.
    async fn current_status(&self, number: u64) -> UsecaseResult<Option<String>> {
        let client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT status FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.map(|r| r.get::<_, String>("status")))
    }

    /// Возврат в работу (ремонтный набор): доменный `can_reopen`
    /// (только Done; причина проверена хендлером до вызова, #2608).
    pub async fn reopen_row(&self, number: u64, actor_kind: &str) -> UsecaseResult<Repair> {
        let Some(cur) = self.current_status(number).await? else {
            return Ok(Repair::NotFound);
        };
        if !Status::can_reopen(uwuwu_usecase::parse_status(&cur), true) {
            return Ok(Repair::WrongStatus);
        }
        let mut client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        tx.execute(
            "UPDATE tasks SET status = 'In Progress', closed_at = NULL, prev_status = NULL, updated_at = now() WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .map_err(db::map_err)?;
        event_as(&tx, Some(number as i64), actor_kind, None, "reopen", "{}").await?;
        self.commit_wake(tx).await?;
        Ok(Repair::Done)
    }

    /// Soft-delete с гардом: двойное удаление не затирает prev_status.
    /// Судья — доменный `can_delete` (причина проверена хендлером, #2608).
    pub async fn soft_delete(&self, number: u64, actor_kind: &str) -> UsecaseResult<Repair> {
        let Some(cur) = self.current_status(number).await? else {
            return Ok(Repair::NotFound);
        };
        if cur == "Deleted" {
            return Ok(Repair::AlreadyDeleted);
        }
        if !Status::can_delete(uwuwu_usecase::parse_status(&cur), true) {
            return Ok(Repair::WrongStatus);
        }
        let mut client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute(
                "UPDATE tasks SET prev_status = status, status = 'Deleted', closed_at = NULL, updated_at = now() WHERE number = $1 AND status <> 'Deleted'",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Ok(Repair::AlreadyDeleted);
        }
        event_as(
            &tx,
            Some(number as i64),
            actor_kind,
            None,
            "soft_delete",
            "{}",
        )
        .await?;
        self.commit_wake(tx).await?;
        Ok(Repair::Done)
    }

    /// Восстановление: только из Deleted, статус — prev_status или Todo.
    pub async fn restore_row_repair(&self, number: u64, actor_kind: &str) -> UsecaseResult<Repair> {
        let Some(cur) = self.current_status(number).await? else {
            return Ok(Repair::NotFound);
        };
        if cur != "Deleted" {
            return Ok(Repair::NotDeleted);
        }
        // Гейт доставки ветки (#2610): restore воскрешает prev-статус;
        // prev=Done с недоставленной веткой (и Unknown-проба) —
        // отказ до транзакции, строка остаётся Deleted (явный
        // контракт раунда 2: у restore объяснённого обхода нет).
        let prev_pre = self.prev_status_of(number).await?;
        let restored_pre = prev_pre
            .as_deref()
            .map(uwuwu_usecase::parse_status)
            .filter(|s| *s != Status::Empty)
            .unwrap_or(Status::Todo);
        self.guard_branch_delivery(number, restored_pre).await?;
        let mut client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        // Предохранитель Review (#2482): восстановление воскрешает
        // prev-статус; если он Review при automerge без PR-ячейки —
        // отказ до UPDATE, строка остаётся Deleted (лечится заполнением
        // PR-ячейки или automerge off обычным PATCH, затем повтор).
        let prev: Option<String> = tx
            .query_opt(
                "SELECT prev_status FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?
            .and_then(|r| r.get::<_, Option<String>>("prev_status"));
        let prev_status = prev.as_deref().map(uwuwu_usecase::parse_status);
        let restored = prev_status
            .filter(|s| !matches!(s, Status::Empty | Status::Deleted))
            .unwrap_or(Status::Todo);
        // Судья восстановления — доменный `can_restore` (#2608).
        if !Status::can_restore(Status::Deleted, restored, prev_status) {
            return Ok(Repair::WrongStatus);
        }
        self.guard_review_entry(&tx, number, restored).await?;
        // Исполнитель пишет вычисленный судьёй статус, а не сырой
        // prev_status: невалидный prev (пустой/мусор/Deleted) обязан
        // уходить в Todo по доменному обещанию can_restore (#2608).
        let restored_name = uwuwu_usecase::status_name(restored);
        tx.execute(
            "UPDATE tasks SET status = $2, closed_at = CASE WHEN $2 = 'Done' THEN COALESCE(closed_at, now()) ELSE NULL END, prev_status = NULL, updated_at = now() WHERE number = $1 AND status = 'Deleted'",
            &[&(number as i64), &restored_name],
        )
        .await
        .map_err(db::map_err)?;
        event_as(&tx, Some(number as i64), actor_kind, None, "restore", "{}").await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(Repair::Done)
    }
}

impl PostgresBoard {
    /// Предохранитель входа в Review на прямой записи (#2482, предикат
    /// — доменный #2608): automerge без PR-ячейки в Review не пускает.
    /// Единственный прямой писатель в Review здесь — восстановление.
    pub(crate) async fn guard_review_entry(
        &self,
        tx: &deadpool_postgres::Transaction<'_>,
        number: u64,
        target: Status,
    ) -> UsecaseResult<()> {
        if target != Status::UserReview {
            return Ok(());
        }
        let row = tx
            .query_opt(
                "SELECT status, automerge, pr_url FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(crate::db::map_err)?;
        let Some(row) = row else {
            return Ok(());
        };
        let current = uwuwu_usecase::parse_status(&row.get::<_, String>("status"));
        let automerge = row.get::<_, bool>("automerge");
        let pr_url: Option<String> = row.get("pr_url");
        let has_pr = pr_url
            .as_deref()
            .is_some_and(|p| uwuwu_domain::PrUrl::parse(p).is_some());
        if Status::review_entry_refused(target, current, automerge, has_pr) {
            return Err(uwuwu_usecase::UsecaseError::Board(format!(
                "transition → {:?} refused ({}): automerge is on and \
                 the PR cell is empty — the automerge daemon has nothing to \
                 probe/merge; fill the PR cell (the PR URL for a code row, the \
                 wiki artifact URL for a docs-only row), or consciously set \
                 automerge: false first, then retry",
                uwuwu_usecase::status_name(target),
                uwuwu_domain::REVIEW_REFUSAL_MARK
            )));
        }
        Ok(())
    }

    /// Одно-колоночная правка с журналом (колонки — только литералы кода).
    pub async fn update_col(
        &self,
        number: u64,
        col: &str,
        value: Option<&str>,
        op: &str,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_repair")
            .await
            .map_err(db::map_err)?;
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
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(())
    }
}

//! IssueFieldStore, GoalsRepo, CleanBoardRepo и индекс задач поверх
//! PostgreSQL (#1531 С2/С3). Имена полей сессии — те же строки, что
//! живой носитель (контракт load/store юзкейсов).

use super::{event, family_slot, not_found, PostgresBoard};
use crate::db;
use async_trait::async_trait;
use std::collections::HashMap;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot};
use uwuwu_usecase::{
    CleanBoardRepo, Goal, IssueDigest, IssueFieldStore, IssueIndexSource, IssueProbe, RowBinding,
    TaskBoardRepo, UsecaseError, UsecaseResult,
};

/// Имя поля сессии слота (дев-семья Design|Dev — одно поле, #1237).
fn session_field(slot: Slot) -> &'static str {
    match slot {
        Slot::Dev | Slot::Design => "Сессия dev",
        Slot::PlanReview => "Сессия план-ревью",
        Slot::ResultReview => "Сессия ревью кода",
        Slot::TestReview => "Сессия ревью тестов",
        Slot::Test => "Сессия тест",
    }
}

const SESSION_FIELDS: [Slot; 5] = [
    Slot::Dev,
    Slot::PlanReview,
    Slot::ResultReview,
    Slot::TestReview,
    Slot::Test,
];

#[async_trait]
impl IssueFieldStore for PostgresBoard {
    async fn load(&self, number: u64) -> UsecaseResult<HashMap<String, String>> {
        let fields = self.issue_fields(number).await?;
        let mut out = HashMap::new();
        for slot in SESSION_FIELDS {
            if let Some(s) = fields.session(slot) {
                out.insert(session_field(slot).into(), s.as_str().to_string());
            }
        }
        if let Some(s) = fields.session(Slot::PlanReview) {
            out.insert("Сессия ревью".into(), s.as_str().to_string());
        }
        if let Some(b) = fields.branch() {
            out.insert("Branch".into(), b.as_str().to_string());
        }
        if let Some(p) = fields.pr() {
            out.insert("PR".into(), p.as_str().to_string());
        }
        // строковые поля — из tasks (load контракта mockhub)
        let client = self.pool().get().await.map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT priority, automerge, direct, depth, complexity FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if let Some(r) = row {
            out.insert(
                uwuwu_usecase::F_AUTOMERGE.into(),
                if r.get::<_, bool>("automerge") {
                    "on"
                } else {
                    "off"
                }
                .into(),
            );
            out.insert(
                uwuwu_usecase::F_DIRECT.into(),
                if r.get::<_, bool>("direct") {
                    "on"
                } else {
                    "off"
                }
                .into(),
            );
            let depth: String = r.get("depth");
            if depth != "full" {
                out.insert(uwuwu_usecase::F_DEPTH.into(), depth);
            }
            let prio: String = r.get("priority");
            if !prio.is_empty() {
                out.insert(uwuwu_usecase::F_PRIORITY.into(), prio);
            }
            let cx: String = r.get("complexity");
            out.insert(uwuwu_usecase::F_COMPLEXITY.into(), cx);
        }
        Ok(out)
    }

    async fn store(&self, number: u64, patch: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let exists = tx
            .query_opt("SELECT 1 FROM tasks WHERE number = $1", &[&(number as i64)])
            .await
            .map_err(db::map_err)?;
        if exists.is_none() {
            return Err(not_found(number));
        }
        for (name, value) in patch {
            match (*name, value) {
                ("Сессия dev", Some(v)) => {
                    set_session_tx(&tx, number, Slot::Dev, v).await?;
                }
                ("Сессия dev", None) => {
                    clear_session_tx(&tx, number, Slot::Dev).await?;
                }
                ("Сессия план-ревью" | "Сессия ревью", Some(v)) => {
                    set_session_tx(&tx, number, Slot::PlanReview, v).await?;
                }
                ("Сессия план-ревью" | "Сессия ревью", None) => {
                    clear_session_tx(&tx, number, Slot::PlanReview).await?;
                }
                ("Сессия ревью кода", Some(v)) => {
                    set_session_tx(&tx, number, Slot::ResultReview, v).await?;
                }
                ("Сессия ревью кода", None) => {
                    clear_session_tx(&tx, number, Slot::ResultReview).await?;
                }
                ("Сессия ревью тестов", Some(v)) => {
                    set_session_tx(&tx, number, Slot::TestReview, v).await?;
                }
                ("Сессия ревью тестов", None) => {
                    clear_session_tx(&tx, number, Slot::TestReview).await?;
                }
                ("Сессия тест", Some(v)) => {
                    set_session_tx(&tx, number, Slot::Test, v).await?;
                }
                ("Сессия тест", None) => {
                    clear_session_tx(&tx, number, Slot::Test).await?;
                }
                ("Branch", Some(v)) => {
                    if BranchName::parse(v).is_some() {
                        tx.execute(
                            "UPDATE tasks SET branch = $1, updated_at = now() WHERE number = $2",
                            &[&v, &(number as i64)],
                        )
                        .await
                        .map_err(db::map_err)?;
                    }
                }
                ("Branch", None) => {
                    tx.execute(
                        "UPDATE tasks SET branch = NULL, updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                ("PR", Some(v)) => {
                    if PrUrl::parse(v).is_some() {
                        tx.execute(
                            "UPDATE tasks SET pr_url = $1, updated_at = now() WHERE number = $2",
                            &[&v, &(number as i64)],
                        )
                        .await
                        .map_err(db::map_err)?;
                    }
                }
                ("PR", None) => {
                    tx.execute(
                        "UPDATE tasks SET pr_url = NULL, updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_PRIORITY => {
                    let name = uwuwu_usecase::priority_name(uwuwu_usecase::parse_priority(v));
                    tx.execute(
                        "UPDATE tasks SET priority = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, _) if n == uwuwu_usecase::F_PRIORITY => {
                    tx.execute(
                        "UPDATE tasks SET priority = '', updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, v) if n == uwuwu_usecase::F_AUTOMERGE || n == "Autodone" => {
                    let on = v.as_deref().is_some_and(|x| x == "on" || x == "true");
                    tx.execute(
                        "UPDATE tasks SET automerge = $1, updated_at = now() WHERE number = $2",
                        &[&on, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, v) if n == uwuwu_usecase::F_DIRECT => {
                    let on = v.as_deref() == Some("on");
                    tx.execute(
                        "UPDATE tasks SET direct = $1, updated_at = now() WHERE number = $2",
                        &[&on, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_DEPTH => {
                    let name = uwuwu_usecase::depth_name(uwuwu_usecase::parse_depth(v));
                    tx.execute(
                        "UPDATE tasks SET depth = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_COMPLEXITY => {
                    let name = uwuwu_usecase::complexity_name(uwuwu_usecase::parse_complexity(v));
                    tx.execute(
                        "UPDATE tasks SET complexity = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                _ => {}
            }
        }
        event(&tx, Some(number as i64), "edit_fields", "{}").await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }
}

async fn set_session_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    number: u64,
    slot: Slot,
    session: &str,
) -> UsecaseResult<()> {
    let Some(s) = SessionRef::parse(session) else {
        return Ok(());
    };
    let key = uwuwu_usecase::slot_key(family_slot(slot));
    tx.execute(
        "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
        &[&(number as i64), &key],
    )
    .await
    .map_err(db::map_err)?;
    tx.execute(
        "INSERT INTO task_sessions (number, slot, session_id) VALUES ($1, $2, $3)",
        &[&(number as i64), &key, &s.as_str().to_string()],
    )
    .await
    .map_err(db::map_err)?;
    Ok(())
}

async fn clear_session_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    number: u64,
    slot: Slot,
) -> UsecaseResult<()> {
    let key = uwuwu_usecase::slot_key(family_slot(slot));
    tx.execute(
        "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
        &[&(number as i64), &key],
    )
    .await
    .map_err(db::map_err)?;
    Ok(())
}

#[async_trait]
impl uwuwu_usecase::GoalsRepo for PostgresBoard {
    async fn open_goals(&self, project: &str) -> UsecaseResult<Vec<Goal>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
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
                 WHERE number = $1",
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
                "SELECT prev_status FROM tasks WHERE number = $1 FOR UPDATE",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(not_found(number));
        };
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

#[async_trait]
impl IssueIndexSource for PostgresBoard {
    async fn recent_issues(&self, limit: usize) -> UsecaseResult<Vec<IssueDigest>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number, title, body FROM tasks ORDER BY number DESC LIMIT $1",
                &[&(limit as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| IssueDigest {
                number: r.get::<_, i64>("number") as u64,
                title: r.get("title"),
                body: r.get("body"),
            })
            .collect())
    }
}

/// Rename статуса на PG-носителе (#1531): имена статусов — канон кода
/// (naming.rs), а не опции доски; операция честно отказывает, каталог
/// и распределение отдаются из домена и таблицы tasks.
#[async_trait]
impl uwuwu_usecase::BoardStatusRepo for PostgresBoard {
    async fn fresh_field(&self, _board: &str) -> UsecaseResult<uwuwu_usecase::StatusFieldImage> {
        const CANON: &[uwuwu_domain::Status] = &[
            uwuwu_domain::Status::Draft,
            uwuwu_domain::Status::Analys,
            uwuwu_domain::Status::ReviewAnalys,
            uwuwu_domain::Status::Todo,
            uwuwu_domain::Status::Design,
            uwuwu_domain::Status::ReviewPlan,
            uwuwu_domain::Status::InProgress,
            uwuwu_domain::Status::ReviewResult,
            uwuwu_domain::Status::Testing,
            uwuwu_domain::Status::ReviewTesting,
            uwuwu_domain::Status::UserReview,
            uwuwu_domain::Status::Done,
            uwuwu_domain::Status::NeedsAttention,
            uwuwu_domain::Status::Wait,
            uwuwu_domain::Status::Deleted,
        ];
        Ok(uwuwu_usecase::StatusFieldImage {
            field_node_id: "postgres-status-canon".into(),
            options: CANON
                .iter()
                .map(|s| {
                    let name = uwuwu_usecase::status_name(*s);
                    uwuwu_usecase::StatusOption {
                        id: format!("pgstat-{}", name.to_lowercase().replace(' ', "-")),
                        name: name.to_string(),
                        color: None,
                        description: None,
                    }
                })
                .collect(),
        })
    }

    async fn fresh_distribution(
        &self,
        board: &str,
    ) -> UsecaseResult<std::collections::HashMap<u64, Option<String>>> {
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
        let mut out = std::collections::HashMap::new();
        for r in &rows {
            let raw: String = r.get("status");
            out.insert(
                r.get::<_, i64>("number") as u64,
                if raw.is_empty() { None } else { Some(raw) },
            );
        }
        Ok(out)
    }

    async fn rename(
        &self,
        _image: &uwuwu_usecase::StatusFieldImage,
        _option_id: &str,
        _new_name: &str,
    ) -> UsecaseResult<Vec<uwuwu_usecase::StatusOption>> {
        Err(UsecaseError::Board(
            "postgres board: статус — канон кода (#1531), rename на носителе не поддерживается"
                .into(),
        ))
    }

    async fn verify_catalog(&self, board: &str) -> UsecaseResult<Vec<(String, String)>> {
        let image = self.fresh_field(board).await?;
        Ok(image.options.into_iter().map(|o| (o.id, o.name)).collect())
    }

    fn invalidate_meta(&self, _board: &str) {}
}

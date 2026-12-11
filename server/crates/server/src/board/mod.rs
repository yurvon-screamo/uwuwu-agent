//! PostgreSQL-адаптер доски задач (#1531): задачи, комментарии, сессии,
//! ревизии тел, журнал событий и цели живут в таблицах миграции V3.
//! Порты прежние; семантика — как у MemoryHub, носитель — SQL.

pub mod fields;
pub mod import;
pub mod repo;

use crate::db;
use deadpool_postgres::Pool;
use std::collections::BTreeMap;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot, Status, Task, TaskFields, Vcs};
use uwuwu_usecase::{slot_key, UsecaseError, UsecaseResult};

pub struct PostgresBoard {
    pool: Pool,
    /// (project, board) из конфига: board — имя доски, project — ключ строк.
    boards: Vec<(String, String)>,
}

impl PostgresBoard {
    pub fn new(pool: Pool, boards: Vec<(String, String)>) -> Self {
        Self { pool, boards }
    }

    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    /// Проект по имени доски; неизвестная доска — сама строка как проект
    /// (стенды и пустой board: фильтр проекта снимается вызывавшим).
    pub fn project_of(&self, board: &str) -> Option<String> {
        if board.is_empty() {
            return None;
        }
        self.boards
            .iter()
            .find(|(_, b)| b == board)
            .map(|(p, _)| p.clone())
            .or_else(|| {
                self.boards
                    .iter()
                    .find(|(p, _)| p == board)
                    .map(|(p, _)| p.clone())
            })
    }

    async fn client(&self) -> UsecaseResult<deadpool_postgres::Object> {
        self.pool.get().await.map_err(db::map_err)
    }

    /// Журнал событий: строка в той же транзакции мутации.
    pub async fn event_assoc(
        tx: &deadpool_postgres::Transaction<'_>,
        number: Option<i64>,
        op: &str,
        payload: &str,
    ) -> UsecaseResult<()> {
        tx.execute(
            "INSERT INTO task_events (number, actor_kind, op, payload) \
             VALUES ($1, 'agent', $2, $3::text::jsonb)",
            &[&number, &op, &payload],
        )
        .await
        .map_err(db::map_err)?;
        Ok(())
    }
}

/// Дев-семья делит одну ячейку сессии (Design|Dev, зеркало mockhub #1237).
pub fn family_slot(slot: Slot) -> Slot {
    match slot {
        Slot::Design => Slot::Dev,
        other => other,
    }
}

/// Журнал событий: строка в той же транзакции мутации.
pub async fn event(
    tx: &deadpool_postgres::Transaction<'_>,
    number: Option<i64>,
    op: &str,
    payload: &str,
) -> UsecaseResult<()> {
    PostgresBoard::event_assoc(tx, number, op, payload).await
}

/// Строка tasks в доменный Task (без полей сессий/ветки — их ставит fields_of).
pub fn row_to_task(row: &tokio_postgres::Row) -> Task {
    let number: i64 = row.get("number");
    let status_raw: String = row.get("status");
    let mut task = Task::new(
        number as u64,
        row.get("title"),
        uwuwu_usecase::parse_status(&status_raw),
    );
    let kind: Option<String> = row.get("kind");
    task.set_kind(kind.as_deref().and_then(uwuwu_usecase::parse_task_type));
    let priority: String = row.get("priority");
    task.set_priority(uwuwu_usecase::parse_priority(&priority));
    let complexity: String = row.get("complexity");
    task.set_complexity(uwuwu_usecase::parse_complexity(&complexity));
    let automerge: bool = row.get("automerge");
    task.set_automerge(automerge);
    let direct: bool = row.get("direct");
    task.set_direct(direct);
    let depth: String = row.get("depth");
    task.set_depth(uwuwu_usecase::parse_depth(&depth));
    let closed_ms: Option<i64> = row.try_get("closed_ms").ok().flatten();
    if let Some(c) = closed_ms {
        task.set_closed_at(c as u64);
    }
    task
}

/// Поля задачи (сессии/ветка/PR/приоритет/классы) из строк tasks+task_sessions.
pub async fn fields_of(
    client: &deadpool_postgres::Client,
    number: u64,
) -> UsecaseResult<TaskFields> {
    let row = client
        .query_opt(
            "SELECT branch, pr_url, priority, direct, complexity, depth, automerge \
             FROM tasks WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .map_err(db::map_err)?;
    let Some(row) = row else {
        return Ok(TaskFields::default());
    };
    let branch: Option<String> = row.get("branch");
    let pr_url: Option<String> = row.get("pr_url");
    let vcs = match (branch, pr_url) {
        (Some(b), Some(p)) => match (BranchName::parse(&b), PrUrl::parse(&p)) {
            (Some(branch), Some(url)) => Vcs::PullRequest { branch, url },
            (Some(branch), None) => Vcs::Branch(branch),
            _ => Vcs::Local,
        },
        (Some(b), None) => match BranchName::parse(&b) {
            Some(branch) => Vcs::Branch(branch),
            None => Vcs::Local,
        },
        (None, Some(p)) => match PrUrl::parse(&p) {
            Some(url) => Vcs::Artifact { url },
            None => Vcs::Local,
        },
        (None, None) => Vcs::Local,
    };
    let priority_raw: String = row.get("priority");
    let direct: bool = row.get("direct");
    let mut assignments: BTreeMap<Slot, SessionRef> = BTreeMap::new();
    let rows = client
        .query(
            "SELECT slot, session_id FROM task_sessions \
             WHERE number = $1 AND cleared_at IS NULL",
            &[&(number as i64)],
        )
        .await
        .map_err(db::map_err)?;
    for r in &rows {
        let slot_raw: String = r.get("slot");
        let sid: String = r.get("session_id");
        if let (Some(slot), Some(session)) = (slot_of_key(&slot_raw), SessionRef::parse(&sid)) {
            assignments.insert(slot, session);
        }
    }
    // семейное развёртывание dev → design (#1237, зеркало mockhub)
    if let Some(s) = assignments.get(&Slot::Dev).cloned() {
        assignments.insert(Slot::Design, s);
    }
    let mut fields = TaskFields::new(
        assignments,
        vcs,
        uwuwu_usecase::parse_priority(&priority_raw),
        direct,
    );
    let complexity_raw: String = row.get("complexity");
    fields.set_complexity(uwuwu_usecase::parse_complexity(&complexity_raw));
    let depth_raw: String = row.get("depth");
    fields.set_depth(uwuwu_usecase::parse_depth(&depth_raw));
    Ok(fields)
}

/// Слот по ключу персист-состояния (обратная сторона slot_key).
pub fn slot_of_key(key: &str) -> Option<Slot> {
    Slot::ALL.into_iter().find(|s| slot_key(*s) == key)
}

pub fn not_found(number: u64) -> UsecaseError {
    UsecaseError::Board(format!("postgres board: #{number} нет"))
}

/// ISO-метка ms для BodyEdit (как в views::iso_utc, только число).
pub fn ms_of(row: &tokio_postgres::Row, col: &str) -> u64 {
    row.get::<_, Option<i64>>(col)
        .map(|c| c as u64)
        .unwrap_or_default()
}

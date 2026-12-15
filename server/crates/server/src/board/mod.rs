//! PostgreSQL-адаптер доски задач (#1531): задачи, комментарии, сессии,
//! ревизии тел, журнал событий и цели живут в таблицах миграции V3.
//! Порты прежние; семантика — как у MemoryHub, носитель — SQL.

pub mod attachments;
pub mod close_guard;
pub mod comments_channel;
pub mod delivery_guard;
pub mod fields;
pub mod fields_device_bindings;
pub mod fields_device_routes;
pub mod fields_devices;
pub mod fields_goals;
pub mod fields_store;
pub mod repo;
pub mod repo_read;
pub mod repo_repair;
pub mod repo_write;
pub mod repo_write2;
pub mod review_guard;
pub mod session_lookup;
pub mod wakeup;

use crate::db;
use deadpool_postgres::Pool;
use std::collections::BTreeMap;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot, Task, TaskFields, Vcs};
use uwuwu_usecase::{slot_key, BranchDeliveryProbe, UsecaseError, UsecaseResult};

tokio::task_local! {
    /// Актор текущего REST-вызова (скоуп владельца на writer-пути, Common-1
    /// раунда 2): адаптер читает его в event() вместо литерала agent.
    pub static ACTOR_KIND: String;
}

/// Актор по умолчанию для MCP/конвейерных путей без скоупа.
pub fn current_actor() -> String {
    ACTOR_KIND
        .try_with(|a| a.clone())
        .unwrap_or_else(|_| "agent".to_string())
}

/// Выполнить будущую работу под актором (REST-владелец).
pub async fn scoped_actor<Fut: std::future::Future>(kind: &str, fut: Fut) -> Fut::Output {
    ACTOR_KIND.scope(kind.to_string(), fut).await
}

pub struct PostgresBoard {
    pool: Pool,
    /// (project, board) из конфига: board — имя доски, project — ключ строк.
    boards: Vec<(String, String)>,
    /// Wakeup тиклупа (#2348): общий инстанс ставит main через with_wakeup.
    pub(crate) wake: wakeup::TickWakeup,
    /// Проба доставки ветки (#2610): main ставит после сборки
    /// SessionRouter (доска создаётся раньше роутера) — интерьерная
    /// мутабельность, установка одна на старте.
    delivery_probe: std::sync::RwLock<Option<std::sync::Arc<dyn BranchDeliveryProbe>>>,
}

impl PostgresBoard {
    pub fn new(pool: Pool, boards: Vec<(String, String)>) -> Self {
        Self {
            pool,
            boards,
            wake: wakeup::TickWakeup::new(),
            delivery_probe: std::sync::RwLock::new(None),
        }
    }

    /// Подключить пробу доставки ветки (#2610) — зовёт main после
    /// сборки роутера сессий; без неё гейт видит Unknown (fail-closed).
    pub fn set_delivery_probe(&self, probe: std::sync::Arc<dyn BranchDeliveryProbe>) {
        *self.delivery_probe.write().expect("delivery_probe lock") = Some(probe);
    }

    /// Текущая проба доставки доски (порт TaskBoardRepo ниже — тот же
    /// Arc для основного пути usecase и PG-зеркала).
    pub(crate) fn delivery_probe_arc(&self) -> Option<std::sync::Arc<dyn BranchDeliveryProbe>> {
        self.delivery_probe
            .read()
            .expect("delivery_probe lock")
            .clone()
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

    /// Журнал событий: строка в той же транзакции мутации.
    pub async fn event_assoc_as(
        tx: &deadpool_postgres::Transaction<'_>,
        number: Option<i64>,
        actor_kind: &str,
        actor_ref: Option<&str>,
        op: &str,
        payload: &str,
    ) -> UsecaseResult<()> {
        tx.execute(
            "INSERT INTO task_events (number, actor_kind, actor_ref, op, payload) \
             VALUES ($1, $2, $3, $4, $5::text::jsonb)",
            &[&number, &actor_kind, &actor_ref, &op, &payload],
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
    event_as(tx, number, &current_actor(), None, op, payload).await
}

/// Журнал событий с явным актором (ремонтный набор и REST-владелец).
pub async fn event_as(
    tx: &deadpool_postgres::Transaction<'_>,
    number: Option<i64>,
    actor_kind: &str,
    actor_ref: Option<&str>,
    op: &str,
    payload: &str,
) -> UsecaseResult<()> {
    PostgresBoard::event_assoc_as(tx, number, actor_kind, actor_ref, op, payload).await
}

/// Исход ремонтной операции адаптера: обработчик маппит в HTTP-статусы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    Done,
    NotFound,
    AlreadyDeleted,
    NotDeleted,
    WrongStatus,
}

/// Батч-чтение полей доски одним запросом сессий (анти-N+1, Common-8 ревью):
/// все текущие сессии одним SELECT вместо fields_of на строку.
pub async fn fields_of_many(
    client: &deadpool_postgres::Client,
    rows: &[(u64, tokio_postgres::Row)],
) -> UsecaseResult<Vec<TaskFields>> {
    use std::collections::HashMap as StdHashMap;
    let mut by_number: StdHashMap<u64, BTreeMap<Slot, SessionRef>> = StdHashMap::new();
    if !rows.is_empty() {
        let numbers: Vec<i64> = rows.iter().map(|(n, _)| *n as i64).collect();
        let srows = client
            .query(
                "SELECT number, slot, session_id FROM task_sessions                  WHERE number = ANY($1) AND cleared_at IS NULL",
                &[&numbers],
            )
            .await
            .map_err(db::map_err)?;
        for r in &srows {
            let n = r.get::<_, i64>("number") as u64;
            let slot_raw: String = r.get("slot");
            let sid: String = r.get("session_id");
            if let (Some(slot), Some(session)) = (slot_of_key(&slot_raw), SessionRef::parse(&sid)) {
                by_number.entry(n).or_default().insert(slot, session);
            }
        }
    }
    let mut out = Vec::with_capacity(rows.len());
    for (number, row) in rows {
        let branch: Option<String> = row.try_get("branch").unwrap_or(None);
        let pr_url: Option<String> = row.try_get("pr_url").unwrap_or(None);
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
        let mut assignments = by_number.remove(number).unwrap_or_default();
        if let Some(s) = assignments.get(&Slot::Dev).cloned() {
            assignments.insert(Slot::Design, s);
        }
        let priority_raw: String = row.get("priority");
        let direct: bool = row.get("direct");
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
        let prev_raw: Option<String> = row.try_get("prev_status").ok().flatten();
        fields.set_prev_status(
            prev_raw
                .as_deref()
                .map(uwuwu_usecase::parse_status)
                .filter(|s| *s != uwuwu_domain::Status::Empty),
        );
        out.push(fields);
    }
    Ok(out)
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
            "SELECT branch, pr_url, priority, direct, complexity, depth, automerge, prev_status \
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
    let prev_raw: Option<String> = row.get("prev_status");
    fields.set_prev_status(
        prev_raw
            .as_deref()
            .map(uwuwu_usecase::parse_status)
            .filter(|s| *s != uwuwu_domain::Status::Empty),
    );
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

//! IssueFieldStore, GoalsRepo и индекс задач поверх
//! PostgreSQL (#1531 С2/С3). Имена полей сессии — те же строки, что
//! живой носитель (контракт load/store юзкейсов).

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use std::collections::HashMap;
use uwuwu_domain::Slot;
use uwuwu_usecase::{IssueFieldStore, TaskBoardRepo, UsecaseResult};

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
        let client = crate::db::checkout(self.pool(), "board.fields")
            .await
            .map_err(db::map_err)?;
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
        self.store_impl(number, patch).await
    }
}

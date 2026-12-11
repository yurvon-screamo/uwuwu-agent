//! Юнит-тесты роутера «проект → executor» на фейках гейтвея.

use crate::error::UsecaseResult;
use crate::ports::{AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;

/// Фейк исполнителя: create_session метит id именем (доказательство
/// маршрута), list/export — настраиваемые сценарии.
struct FakeGw {
    name: &'static str,
    list: Option<Vec<SessionInfo>>,
    exports: HashMap<String, String>,
}

impl FakeGw {
    fn serving(name: &'static str, ids: &[&str]) -> Self {
        Self {
            name,
            list: Some(
                ids.iter()
                    .map(|id| SessionInfo {
                        id: (*id).to_string(),
                        parent_id: None,
                        title: String::new(),
                        agent: String::new(),
                        directory: String::new(),
                        updated_ms: 0,
                        outcome: String::new(),
                        total_tokens: 0,
                        busy: false,
                    })
                    .collect(),
            ),
            exports: ids
                .iter()
                .map(|id| ((*id).to_string(), format!("export-of-{id}")))
                .collect(),
        }
    }

    fn failing(name: &'static str) -> Self {
        Self {
            name,
            list: None,
            exports: HashMap::new(),
        }
    }
}

#[async_trait]
impl AgentSessionGateway for FakeGw {
    async fn create_session(&self, _spec: &SessionSpec) -> UsecaseResult<String> {
        Ok(format!("ses-on-{}", self.name))
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        match &self.list {
            Some(list) => Ok(list.clone()),
            None => Err(crate::error::UsecaseError::Session(format!(
                "исполнитель {} недоступен",
                self.name
            ))),
        }
    }
    async fn export_session(&self, s: &str) -> UsecaseResult<String> {
        self.exports
            .get(s)
            .cloned()
            .ok_or_else(|| crate::error::UsecaseError::Session("нет сессии".into()))
    }
}

fn gw(value: FakeGw) -> Arc<dyn AgentSessionGateway> {
    Arc::new(value)
}

#[tokio::test]
async fn project_routes_to_named_executor() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &[])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &[])))],
        HashMap::from([(
            "game-project".to_string(),
            gw(FakeGw::serving("node-b", &[])),
        )]),
    );
    let id = router
        .project("game-project")
        .create_session(&spec())
        .await
        .expect("спавн");
    assert_eq!(id, "ses-on-node-b", "проект уходит на свой исполнитель");
}

#[tokio::test]
async fn unknown_project_falls_back_to_default() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &[])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &[])))],
        HashMap::from([(
            "game-project".to_string(),
            gw(FakeGw::serving("node-b", &[])),
        )]),
    );
    let id = router
        .project("нет-такого")
        .create_session(&spec())
        .await
        .expect("спавн");
    assert_eq!(id, "ses-on-node-a");
}

#[tokio::test]
async fn reachable_union_merges_live_executors() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let (list, failed) = router.list_sessions_reachable().await;
    assert!(failed.is_empty(), "все живы — отказных нет");
    let mut ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["ses-a", "ses-b"]);
}

#[tokio::test]
async fn reachable_union_degrades_when_executor_down() {
    // Деградация по исполнителю (#1450): отказной не роняет скан — его
    // имя честно репортится, живой сохраняет полное зрение своего списка
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::failing("node-b")))],
        HashMap::new(),
    );
    let (list, failed) = router.list_sessions_reachable().await;
    assert_eq!(failed, vec!["node-b".to_string()]);
    assert_eq!(
        list.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["ses-a"],
        "живой исполнитель не теряет зрение при чужом отказе"
    );
    assert_eq!(router.executors_total(), 2);
}

#[tokio::test]
async fn export_falls_over_to_other_executor() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let text = router
        .export_session_any("ses-b")
        .await
        .expect("fan-out находит сессию на втором исполнителе");
    assert_eq!(text, "export-of-ses-b");
}

#[tokio::test]
async fn export_fails_when_session_nowhere_found() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let err = router
        .export_session_any("ses-нет")
        .await
        .expect_err("нет нигде — Err перечисляет причины каждого исполнителя");
    let err = err.to_string();
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
}

fn spec() -> SessionSpec {
    SessionSpec {
        directory: String::new(),
        title: "тест".into(),
        agent: uwuwu_domain::AgentSlot::Default,
        custom_agent: None,
        model: uwuwu_domain::ModelRef::new("zai-coding-plan", "glm-5.4"),
        variant: None,
        bootstrap: false,
    }
}

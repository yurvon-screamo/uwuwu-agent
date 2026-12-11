//! Контракт моделей спавна (#1154, решение владельца 17.11): модель —
//! карта сервера (`SpawnModels`), каждый спавн несёт её в теле сессии;
//! деф-файлы агентов моделей не несут. Тик-спавны покрыты в
//! pipeline/tick_tests.rs.

use crate::spawn_models::models_fixture;

/// Явные алиасы фикстура (uwuwu#1798) — не второй источник из конфига.
fn aliases() -> std::collections::HashMap<String, String> {
    [
        ("flash", "opencode-go/muse-ember-1.1-free#high"),
        ("common", "opencode-go/muse-ember-1.1-free#high"),
        ("smart", "opencode-go/muse-ember-1.1-free#max"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}
use crate::crons::CronUseCase;
use crate::error::UsecaseResult;
use crate::pipeline::analyst::{AnalystBoard, AnalystUseCase};
use crate::pipeline::analyst_review::AnalystReviewUseCase;
use crate::pipeline::dreamer::DreamerUseCase;
use crate::ports::{
    AgentSessionGateway, AssistantReply, Clock, CommentRef, DreamerMark, IssueView, Liveness,
    SessionInfo, SessionSpec, TaskBoardRepo, TickStateStore, WikiRepo,
};
use crate::router::SessionRouter;
use crate::spawn_models::SpawnModels;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use uwuwu_domain::{Agent, Complexity, PeakWindow, Slot, SpawnModel, Status, Task};

/// Канон-карта владельца (единственный механизм моделей — #1154).
fn models() -> Arc<SpawnModels> {
    Arc::new(models_fixture())
}

/// Единственный резолв модели этапа (#1923 ревью раунд 2 Low-1):
/// слот — модель своего агента со сдвигом сложности, нет агента — default.
/// Один вызов на спавн/wakeup/пинг, копий в pipeline больше нет.
#[test]
fn stage_model_resolution_is_single_and_shifted() {
    let models = models();
    for complexity in [Complexity::Low, Complexity::Regular, Complexity::High] {
        for slot in Slot::ALL {
            let expected = Agent::of_slot(slot)
                .map(|agent| models.for_agent_shifted(agent, complexity))
                .unwrap_or_else(|| models.for_default());
            assert_eq!(
                models.for_stage(slot, complexity),
                expected,
                "{slot:?}/{complexity:?}"
            );
            // alias и model лога считаются из одного уровня карты (#1923
            // ревью раунда 3): alias_for_stage указывает на ту же модель.
            let alias = models.alias_for_stage(slot, complexity);
            assert_eq!(
                models.for_stage(slot, complexity),
                *models.model_for_alias(alias)
            );
        }
    }
}

/// Захватывающий шлюз: спеки create_session + выдача list_sessions.
struct CaptureSessions {
    specs: Mutex<Vec<SessionSpec>>,
    listed: Vec<SessionInfo>,
}

impl CaptureSessions {
    fn new(listed: Vec<SessionInfo>) -> Arc<Self> {
        Arc::new(Self {
            specs: Mutex::default(),
            listed,
        })
    }

    fn spec_of(&self) -> Option<SessionSpec> {
        self.specs.lock().unwrap().first().cloned()
    }
}

#[async_trait]
impl AgentSessionGateway for CaptureSessions {
    async fn create_session(&self, spec: &SessionSpec) -> UsecaseResult<String> {
        self.specs.lock().unwrap().push(spec.clone());
        Ok("ses_new".into())
    }
    async fn prompt(&self, _session: &str, _text: &str) -> UsecaseResult<()> {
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
        Ok(Some(1_000))
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(self.listed.clone())
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
}

/// Текущее время: 40 минут; дример-idle порог — 30 минут.
struct TestClock;
impl Clock for TestClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        40 * 60_000
    }
}

/// Минимальный стейт: контракту спавна нужны только дефолты (None/false/0).
#[derive(Default)]
struct NoopState;

impl TickStateStore for NoopState {
    fn last_comment_id_for(&self, _b: &str, _n: u64, _s: Slot, _session: &str) -> Option<String> {
        None
    }
    fn set_last_comment_id_for(&self, _b: &str, _n: u64, _s: Slot, _session: &str, _id: &str) {}
    fn last_seen_status(&self, _b: &str, _n: u64) -> Option<Status> {
        None
    }
    fn set_last_seen_status(&self, _b: &str, _n: u64, _s: Status) {}
    fn dreamer_mark(&self, _s: &str) -> Option<DreamerMark> {
        None
    }
    fn mark_dreamer(&self, _s: &str, _m: DreamerMark) {}
    fn dreamer_session(&self, _s: &str) -> Option<String> {
        None
    }
    fn link_dreamer_session(&self, _s: &str, _d: &str) {}
    fn prune_dreamer(&self, _live: &std::collections::HashSet<String>) {}
    fn dreamer_day_spawns(&self, _d: &str) -> u32 {
        0
    }
    fn mark_dreamer_spawn(&self, _d: &str) {}
    fn last_spawn_ms(&self, _b: &str, _n: u64, _s: Slot) -> Option<u64> {
        None
    }
    fn mark_spawn(&self, _b: &str, _n: u64, _s: Slot, _at: u64) {}
    fn stall_ping(&self, _b: &str, _n: u64) -> Option<(Status, u64, u32)> {
        None
    }
    fn mark_stall_ping(&self, _b: &str, _n: u64, _s: Status, _at: u64) {}
    fn clear_stall(&self, _b: &str, _n: u64) {}
    fn lost_session(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn mark_lost_session(&self, _: &str, _: u64, _: Status) {}
    fn clear_lost_session(&self, _: &str, _: u64) {}
    fn class_conflict_explained(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_class_conflict_explained(&self, _: &str, _: u64, _: bool) {}
    fn clear_spawn_ms(&self, _b: &str, _n: u64, _s: Slot) {}
    fn round_reentry_pending(&self, _b: &str, _n: u64) -> bool {
        false
    }
    fn set_round_reentry_pending(&self, _b: &str, _n: u64) {}
    fn clear_round_reentry_pending(&self, _b: &str, _n: u64) {}
    fn dev_boundary(&self, _b: &str, _n: u64) -> Option<(u32, bool)> {
        None
    }
    fn set_dev_boundary(&self, _b: &str, _n: u64, _: Option<(u32, bool)>) {}
    fn dev_resume(&self, _b: &str, _n: u64) -> Option<u32> {
        None
    }
    fn set_dev_resume(&self, _b: &str, _n: u64, _: Option<u32>) {}
    /// Аналитика: кулдауны волн/ревью и цикл-гварды (#1135).
    fn last_analys_ms(&self, _b: &str, _n: u64) -> Option<u64> {
        None
    }
    fn mark_analys_spawn(&self, _b: &str, _n: u64, _at: u64) {}
    fn last_analys_review_ms(&self, _b: &str, _n: u64) -> Option<u64> {
        None
    }
    fn mark_analys_review_spawn(&self, _b: &str, _n: u64, _at: u64) {}
    fn analys_loop(&self, _b: &str, _n: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_loop(&self, _b: &str, _n: u64, _s: Status, _r: u32) {}
    fn clear_analys_loop(&self, _b: &str, _n: u64) {}
    fn analys_review_loop(&self, _b: &str, _n: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_review_loop(&self, _b: &str, _n: u64, _s: Status, _r: u32) {}
    fn clear_analys_review_loop(&self, _b: &str, _n: u64) {}
    fn prune_analys_guards(&self, _live: &std::collections::HashSet<String>) {}
    fn spawn_loop(&self, _b: &str, _n: u64, _s: Slot) -> Option<(Status, u32)> {
        None
    }
    fn set_spawn_loop(&self, _b: &str, _n: u64, _s: Slot, _st: Status, _r: u32) {}
    fn clear_spawn_loop(&self, _b: &str, _n: u64, _s: Slot) {}
    fn reset_stale_spawn_loops(&self, _b: &str, _n: u64, _c: Status) {}
    fn review_rounds(&self, _b: &str, _n: u64) -> u32 {
        0
    }
    fn set_review_rounds(&self, _b: &str, _n: u64, _r: u32) {}
    fn review_verdict(&self, _b: &str, _n: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        None
    }
    fn set_review_verdict(&self, _b: &str, _n: u64, _v: Option<uwuwu_domain::ReviewVerdict>) {}
    fn own_comment(&self, _id: &str) -> bool {
        false
    }
    fn mark_own_comment(&self, _id: &str, _posted_ms: u64) {}
    fn master_binding(&self, _: &str, _: &str) -> Option<(String, String, String)> {
        None
    }
    fn set_master_binding(&self, _: &str, _: &str, _: &str, _: &str, _: &str) {}
    fn master_compact_ms(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn set_master_compact_ms(&self, _: &str, _: &str, _: u64) {}
    fn prune_master_role(&self, _: &str, _: &std::collections::HashSet<String>) -> bool {
        false
    }
    fn save(&self) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Доска с заданными строками (фантом спавн-контрактов).
struct RowsBoard {
    rows: Vec<Task>,
}

#[async_trait]
impl TaskBoardRepo for RowsBoard {
    async fn read_board(&self, _b: &str) -> UsecaseResult<Vec<Task>> {
        Ok(self.rows.clone())
    }
    async fn set_status(
        &self,
        _b: &str,
        _n: u64,
        _s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(_s).to_string(),
        })
    }
    async fn row_status(&self, _b: &str, _n: u64) -> UsecaseResult<Option<Status>> {
        Ok(None)
    }
    async fn row_exists(&self, _b: &str, n: u64) -> UsecaseResult<bool> {
        Ok(self.rows.iter().any(|t| t.number() == n))
    }
    async fn set_session(&self, _b: &str, _n: u64, _s: Slot, _sess: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _priority: Option<&str>,
        _automerge: Option<bool>,
        _direct: Option<bool>,
        _depth: Option<&str>,
        _complexity: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_branch(
        &self,
        _b: &str,
        _n: u64,
        _branch: &uwuwu_domain::BranchName,
    ) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_pr(&self, _b: &str, _n: u64, _pr_url: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn clear_session(&self, _b: &str, _n: u64, _s: Slot) -> UsecaseResult<()> {
        Ok(())
    }
    async fn post_comment(
        &self,
        _n: u64,
        _body: &str,
    ) -> UsecaseResult<crate::ports::PostedComment> {
        Ok(crate::ports::PostedComment {
            node_id: "posted-1".into(),
            ..Default::default()
        })
    }
    async fn close_issue(&self, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, _n: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(vec![])
    }
    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<IssueView> {
        Ok(IssueView {
            task: Task::new(n, String::new(), Status::Empty),
            body: String::new(),
            comments: vec![],
        })
    }
    async fn issue_fields(&self, _n: u64) -> UsecaseResult<uwuwu_domain::TaskFields> {
        Ok(Default::default())
    }
    async fn create_issue(
        &self,
        _b: &str,
        _p: &str,
        _t: &str,
        _body: &str,
        _kind: Option<&str>,
    ) -> UsecaseResult<u64> {
        Ok(100)
    }
    async fn set_issue_type(&self, _n: u64, _kind: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn rename_issue(&self, _n: u64, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn patch_cells(&self, _n: u64, _m: crate::ports::FmMutator) -> UsecaseResult<()> {
        Ok(())
    }
    async fn close_issue_ext(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }
    async fn replace_body(&self, _n: u64, _b: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Вики: один крон-мастер с расписанием 5m; журнал пуст → ран due.
struct CronWiki;

#[async_trait]
impl WikiRepo for CronWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(match slug {
            "cron/Тест/README" => {
                Some("---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\n\nТело".into())
            }
            _ => None,
        })
    }
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        Ok(if prefix.contains("cron") {
            vec!["cron/Тест/README".into()]
        } else {
            vec![]
        })
    }
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn write_doc(&self, _s: &str, _c: &str, _m: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn append_doc(
        &self,
        _s: &str,
        _l: &str,
        _m: &str,
        _now: &str,
    ) -> UsecaseResult<crate::AppendOutcome> {
        Ok(crate::AppendOutcome {
            lines: 0,
            fm: crate::fm_guard::AppendFm::NoHeader,
        })
    }
}

fn assert_model(spec: Option<SessionSpec>, what: &str, raw: &str) {
    let spec = spec.expect(what);
    let want = SpawnModel::parse(raw).unwrap();
    assert_eq!(
        spec.model, want.model,
        "{what}: модель спавна = карта сервера"
    );
    assert_eq!(spec.variant, want.variant, "{what}: вариант из карты");
}

#[tokio::test]
async fn analyst_review_spawn_carries_model_from_server_map() {
    // Arrange: строка Review Analys — спавн парного ревьювера волны
    let sessions = CaptureSessions::new(vec![]);
    let u = AnalystReviewUseCase {
        board: Arc::new(RowsBoard {
            rows: vec![Task::new(9, "проработанная".into(), Status::ReviewAnalys)],
        }),
        boards: vec![AnalystBoard {
            project: "uwuwu".into(),
            board: "Задачи uwuwu".into(),
            checkout: "/tmp".into(),
        }],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(NoopState),
        clock: Arc::new(TestClock),
        models: models(),
        cup: 7,
        compact: None,
    };

    // Act
    let spawned = u.tick().await.unwrap();

    // Assert
    assert!(spawned >= 1, "ревью-спавн состоялся");
    let aliases = aliases();
    assert_model(
        sessions.spec_of(),
        "ревью-спавн аналитики",
        &aliases["common"],
    );
}

#[tokio::test]
async fn analyst_spawn_carries_model_from_server_map() {
    // Arrange: волна — две строки Analys
    let sessions = CaptureSessions::new(vec![]);
    let u = AnalystUseCase {
        board: Arc::new(RowsBoard {
            rows: vec![
                Task::new(7, "первая".into(), Status::Analys),
                Task::new(8, "вторая".into(), Status::Analys),
            ],
        }),
        boards: vec![AnalystBoard {
            project: "uwuwu".into(),
            board: "Задачи uwuwu".into(),
            checkout: "/tmp".into(),
        }],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(NoopState),
        clock: Arc::new(TestClock),
        models: models(),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };

    // Act
    let spawned = u.tick().await.unwrap();

    // Assert
    assert!(spawned >= 1, "аналитик-спавн состоялся");
    let aliases = aliases();
    assert_model(sessions.spec_of(), "аналитик-спавн", &aliases["common"]);
}

#[tokio::test]
async fn dreamer_spawn_carries_model_from_server_map() {
    // Arrange: уснувшая dev-сессия с финалом и реальной работой
    let sessions = CaptureSessions::new(vec![SessionInfo {
        id: "ses_dev1".into(),
        parent_id: None,
        title: String::new(),
        agent: "developer".into(),
        directory: String::new(),
        updated_ms: 0,
        outcome: "stop".into(),
        total_tokens: 42_000,
        busy: false,
    }]);
    let u = DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(NoopState),
        clock: Arc::new(TestClock),
        models: models(),
        checkout: "/tmp".into(),
        cup: 7,
        peak: PeakWindow::default(),
        tasks: None,
    };

    // Act
    let spawned = u.tick().await.unwrap();

    // Assert
    assert_eq!(spawned, 1, "дример-спавн состоялся");
    let aliases = aliases();
    assert_model(sessions.spec_of(), "дример-спавн", &aliases["smart"]);
}

#[tokio::test]
async fn cron_run_carries_model_from_server_map() {
    // Arrange: якорь первой встречи в прошлом (#1517) — файр состоялся,
    // проверяется карта моделей рана, не якорная семантика.
    let sessions = CaptureSessions::new(vec![]);
    let state = crate::crons::MemCronState::new();
    use crate::ports::CronStateStore;
    state.set_cron_row(
        "Тест",
        crate::ports::CronRow {
            anchor_ms: Some(40 * 60_000 - 300_000),
            ..crate::ports::CronRow::default()
        },
    );
    let u = CronUseCase::new(
        Arc::new(CronWiki),
        Arc::new(SessionRouter::uniform(sessions.clone())),
        Arc::new(TestClock),
        models(),
        std::collections::HashMap::from([("uwuwu".to_string(), "/tmp".to_string())]),
        7,
        state,
        None,
    );

    // Act
    let fired = u.tick().await.unwrap();

    // Assert
    assert_eq!(fired.len(), 1, "крон-файр состоялся");
    // мастер без fm agent — Default-слот → default-модель карты
    let aliases = aliases();
    assert_model(sessions.spec_of(), "крон-спавн", &aliases["common"]);
}

#[test]
fn peak_gate_applies_only_to_glm_provider_1680() {
    // Живая раскладка (#2284): smart больше не GLM — пик никого не держит.
    // Тест пина держит сам предикат peak_applies, поэтому карту собирает
    // с GLM на smart явно.
    let mut glm_aliases = aliases();
    glm_aliases.insert(
        "smart".to_string(),
        "zai-coding-plan/glm-5.4#high".to_string(),
    );
    let assignments: std::collections::HashMap<String, String> =
        crate::spawn_models::test_assignments()
            .into_iter()
            .map(|(key, alias)| (key, alias.as_str().to_string()))
            .collect();
    let models = SpawnModels::from_config(&glm_aliases, &assignments, "zai-coding-plan")
        .expect("явная GLM-карта валидна");
    // GLM-провайдер: peak держит их этапы (#1919: flash/common ушли на opencode-go,
    // под peak остался только smart — ревьюверы и дример).
    for agent in [
        Agent::PlanReviewer,
        Agent::CodeQualityReviewer,
        Agent::TestReviewer,
        Agent::Dreamer,
    ] {
        assert!(
            crate::spawn_models::peak_applies(&models.for_agent(agent), "zai-coding-plan"),
            "GLM-этап должен попадать под peak: {agent:?}"
        );
    }
    // flash и common — opencode-go: без отложек.
    for agent in [
        Agent::Developer,
        Agent::Tester,
        Agent::Analyst,
        Agent::AnalystReviewer,
    ] {
        assert!(
            !crate::spawn_models::peak_applies(&models.for_agent(agent), "zai-coding-plan"),
            "не-GLM этап не должен попадать под peak: {agent:?}"
        );
    }
    // default — common (#1833): тоже не-GLM.
    assert!(!crate::spawn_models::peak_applies(
        &models.for_default(),
        "zai-coding-plan"
    ));
}

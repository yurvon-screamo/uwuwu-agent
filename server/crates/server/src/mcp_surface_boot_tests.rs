//! Пины boot-pass поверхности MCP (#2658, триггер 1): distinct-локации
//! журнала, пустые пропущены, дедлайн — отложенные, ошибка не останавливает.

use super::{mcp_surface_boot_pass, mcp_surface_boot_pass_executor};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uwuwu_usecase::{
    AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec, UsecaseError,
    UsecaseResult,
};

#[derive(Clone, Copy)]
enum Behavior {
    Fresh,
    Transitioned,
    SkippedDead,
    Fail,
    Hang,
}
struct FakeGateway {
    calls: Arc<Mutex<Vec<String>>>,
    behaviors: HashMap<String, Behavior>,
    listing: Vec<SessionInfo>,
}

impl FakeGateway {
    fn new(behaviors: &[(&str, Behavior)]) -> Arc<Self> {
        Self::with_listing(behaviors, Vec::new())
    }
    fn with_listing(behaviors: &[(&str, Behavior)], listing: Vec<SessionInfo>) -> Arc<Self> {
        Arc::new(Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            behaviors: behaviors.iter().map(|(d, b)| (d.to_string(), *b)).collect(),
            listing,
        })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls lock").clone()
    }
}
#[async_trait]
impl AgentSessionGateway for FakeGateway {
    async fn create_session(&self, _s: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_fake".into())
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(self.listing.clone())
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
    async fn mcp_surface_refresh(
        &self,
        directory: &str,
    ) -> UsecaseResult<uwuwu_usecase::McpSurfaceOutcome> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(directory.to_string());
        match self
            .behaviors
            .get(directory)
            .copied()
            .unwrap_or(Behavior::Fresh)
        {
            Behavior::Fresh => Ok(uwuwu_usecase::McpSurfaceOutcome::Fresh),
            Behavior::Transitioned => Ok(uwuwu_usecase::McpSurfaceOutcome::Transitioned),
            Behavior::SkippedDead => Ok(uwuwu_usecase::McpSurfaceOutcome::SkippedDead),
            Behavior::Fail => Err(UsecaseError::McpPreflight(format!(
                "fake refresh failed ({directory})"
            ))),
            Behavior::Hang => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                Ok(uwuwu_usecase::McpSurfaceOutcome::Transitioned)
            }
        }
    }
}

fn info(directory: &str) -> SessionInfo {
    SessionInfo {
        id: format!("ses-{directory}"),
        title: "probe".into(),
        agent: "tester".into(),
        directory: directory.into(),
        updated_ms: 0,
        parent_id: None,
        outcome: String::new(),
        total_tokens: 0,
        busy: false,
    }
}
#[tokio::test]
async fn boot_pass_dedups_directories_skips_empty_and_counts() {
    let fake = FakeGateway::new(&[
        ("/a", Behavior::Transitioned),
        ("/b", Behavior::Fresh),
        ("/dead", Behavior::SkippedDead),
    ]);
    let gw: uwuwu_usecase::Gateway = fake.clone();
    let infos = vec![
        info(""),
        info("/a"),
        info("/a"),
        info("/b"),
        info(""),
        info("/dead"),
    ];
    let counts = mcp_surface_boot_pass_executor(
        &gw,
        "fake-exec",
        &infos,
        Instant::now(),
        Duration::from_secs(60),
    )
    .await;
    assert_eq!(
        fake.calls(),
        ["/a".to_string(), "/b".to_string(), "/dead".to_string()],
        "distinct-директории по разу, в порядке журнала"
    );
    assert_eq!(
        (counts.applied, counts.fresh, counts.skipped_dead),
        (1, 1, 1),
        "transitioned, fresh и skipped_dead посчитаны раздельно (#2684)"
    );
    assert!(
        counts.deferred.is_empty(),
        "отложенных нет: {:?}",
        counts.deferred
    );
}

#[tokio::test]
async fn boot_pass_defers_all_locations_past_deadline_without_calls() {
    let fake = FakeGateway::new(&[("/a", Behavior::Transitioned)]);
    let gw: uwuwu_usecase::Gateway = fake.clone();
    // Старт детерминированно в прошлом: elapsed (70 с) > дедлайна (60 с)
    // без сна и без гонки с реальным временем.
    let started = Instant::now() - Duration::from_secs(70);
    let infos = vec![info("/a"), info("/b")];
    let counts =
        mcp_surface_boot_pass_executor(&gw, "fake-exec", &infos, started, Duration::from_secs(60))
            .await;
    assert_eq!(
        fake.calls(),
        Vec::<String>::new(),
        "за дедлайном refresh не вызывается"
    );
    assert_eq!(
        (counts.applied, counts.fresh, counts.skipped_dead),
        (0, 0, 0)
    );
    assert_eq!(
        counts.deferred,
        ["fake-exec:/a".to_string(), "fake-exec:/b".to_string()],
        "все локации отложены с именем исполнителя"
    );
}

#[tokio::test]
async fn boot_pass_location_error_continues_with_next_location() {
    let fake = FakeGateway::new(&[("/a", Behavior::Fail), ("/b", Behavior::Transitioned)]);
    let gw: uwuwu_usecase::Gateway = fake.clone();
    let infos = vec![info("/a"), info("/b")];
    let counts = mcp_surface_boot_pass_executor(
        &gw,
        "fake-exec",
        &infos,
        Instant::now(),
        Duration::from_secs(60),
    )
    .await;
    assert_eq!(
        fake.calls(),
        ["/a".to_string(), "/b".to_string()],
        "ошибка первой локации не останавливает проход"
    );
    assert_eq!(
        (counts.applied, counts.fresh),
        (1, 0),
        "успешная вторая локация применена"
    );
    assert!(
        counts.deferred.is_empty(),
        "отложенных нет: {:?}",
        counts.deferred
    );
}

#[tokio::test]
async fn boot_pass_hanging_location_is_deferred_within_remaining_budget() {
    let fake = FakeGateway::new(&[("/hang", Behavior::Hang)]);
    let gw: uwuwu_usecase::Gateway = fake.clone();
    // Wall-clock assert не нужен: без timeout остатка refresh завершился бы
    // Ok(true) после 400 мс сна фейка — applied=1 и пустой deferred. Исход
    // deferred сам доказывает срабатывание по бюджету, без тайминг-пина.
    let counts = mcp_surface_boot_pass_executor(
        &gw,
        "fake-exec",
        &[info("/hang")],
        Instant::now(),
        Duration::from_millis(80),
    )
    .await;
    assert_eq!(
        counts.deferred,
        ["fake-exec:/hang".to_string()],
        "висящий serve уходит в отложенные по остатку дедлайна"
    );
    assert_eq!(
        (counts.applied, counts.fresh, counts.skipped_dead),
        (0, 0, 0)
    );
}

/// Стор-шпион (#2684): пишет flushDead в общий с гейтвеем журнал —
/// порядок обязан быть «refresh последней локации, затем flush»
/// (персист собирает отметки всего прохода; мутации удаления
/// вызова и переноса flush до цикла краснеют).
struct SpyStore {
    order: Arc<Mutex<Vec<String>>>,
}

impl uwuwu_usecase::McpSurfaceStore for SpyStore {
    fn mcp_surface_get(&self, _base: &str, _directory: &str) -> Option<String> {
        None
    }
    fn mcp_surface_set(&self, _base: &str, _directory: &str, _surface_hash: &str) {}
    fn mcp_surface_flush_dead(&self) {
        self.order
            .lock()
            .expect("order lock")
            .push("flush".to_string());
    }
}

#[tokio::test]
async fn boot_pass_flushes_dead_registry_once_at_end_of_pass() {
    // Два исполнителя: flush внутри цикла по исполнителям дал бы
    // ["/a", "flush", "/b", "flush"] — порядок ловит мутацию (#2684).
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let gw_a: uwuwu_usecase::Gateway = Arc::new(FakeGateway {
        calls: order.clone(),
        behaviors: HashMap::from([("/a".to_string(), Behavior::SkippedDead)]),
        listing: vec![info("/a")],
    });
    let gw_b: uwuwu_usecase::Gateway = Arc::new(FakeGateway {
        calls: order.clone(),
        behaviors: HashMap::from([("/b".to_string(), Behavior::SkippedDead)]),
        listing: vec![info("/b")],
    });
    let router = uwuwu_usecase::SessionRouter::new(
        "exec-a",
        gw_a,
        vec![("exec-b".to_string(), gw_b)],
        HashMap::new(),
    );
    let spy = Arc::new(SpyStore {
        order: order.clone(),
    });
    let store: Arc<dyn uwuwu_usecase::McpSurfaceStore> = spy.clone();
    mcp_surface_boot_pass(&router, &store).await;
    assert_eq!(
        order.lock().expect("order lock").as_slice(),
        ["/a".to_string(), "/b".to_string(), "flush".to_string()],
        "один flushDead на проход после всех исполнителей"
    );
}

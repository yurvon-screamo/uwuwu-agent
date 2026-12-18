//! Пины тестировщика #2684, раунд 2: шов boot-pass через гейтвейную
//! ручку и уровни tracing-событий реестра мёртвых.

use super::*;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};
use uwuwu_usecase::AgentSessionGateway;

type LogRecord = (String, String);

struct LogFields<'a>(&'a mut Vec<(String, String)>);

impl tracing::field::Visit for LogFields<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
}

struct LogRouter;

impl tracing::Subscriber for LogRouter {
    fn enabled(&self, _meta: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn register_callsite(&self, _meta: &tracing::Metadata<'_>) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }
    fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _follows: &tracing::Id, _span: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let Some(trap) = TRAP.with(|t| t.borrow().clone()) else {
            return;
        };
        let mut fields = Vec::new();
        event.record(&mut LogFields(&mut fields));
        let name = fields
            .iter()
            .find(|(f, _)| f == "event")
            .map(|(_, v)| v.trim_matches('"').to_string())
            .unwrap_or_default();
        trap.lock()
            .expect("trap lock")
            .push((event.metadata().level().to_string(), name));
    }
    fn enter(&self, _span: &tracing::Id) {}
    fn exit(&self, _span: &tracing::Id) {}
}

thread_local! {
    static TRAP: RefCell<Option<Arc<Mutex<Vec<LogRecord>>>>> = const { RefCell::new(None) };
}

struct TrapGuard(Option<Arc<Mutex<Vec<LogRecord>>>>);

impl Drop for TrapGuard {
    fn drop(&mut self) {
        TRAP.with(|t| *t.borrow_mut() = self.0.take());
    }
}

#[cfg(target_os = "linux")]
#[used]
#[link_section = ".init_array"]
static INSTALL_ROUTER: extern "C" fn() = install_router;

#[cfg(target_os = "linux")]
extern "C" fn install_router() {
    let _ = tracing::subscriber::set_global_default(LogRouter);
}

fn trap_logs() -> (TrapGuard, Arc<Mutex<Vec<LogRecord>>>) {
    static ROUTER: OnceLock<()> = OnceLock::new();
    ROUTER.get_or_init(|| {
        let _ = tracing::subscriber::set_global_default(LogRouter);
        tracing::callsite::rebuild_interest_cache();
    });
    let records = Arc::new(Mutex::new(Vec::new()));
    let prev = TRAP.with(|t| t.borrow_mut().replace(Arc::clone(&records)));
    (TrapGuard(prev), records)
}

/// Гейтвейная ручка boot-pass (trait `mcp_surface_refresh` через
/// `mcp_surface_refresh_op`) обязана сохранять право реестра: помеченная
/// локация — `SkippedDead` без HTTP, GET-404 на доказанной базе —
/// `SkippedDead` с отметкой. Мутации: `true → false` в обёртке и
/// подмена ручки на префлайт — красные.
#[tokio::test]
async fn gateway_refresh_handle_reaches_dead_registry() {
    let (base, hits) = stub(vec![c404(), c404()]);
    let store = fake();
    proven(&store, &base);
    store.mcp_surface_dead_mark(&base, "/tmp/marked");
    let client = client(base.clone(), store.clone());

    assert_eq!(
        client
            .mcp_surface_refresh("/tmp/marked")
            .await
            .expect("skip"),
        McpSurfaceOutcome::SkippedDead,
        "помеченная локация через гейтвейную ручку — пропуск"
    );
    assert!(
        hits.lock().unwrap().is_empty(),
        "пропуск по реестру не делает HTTP"
    );
    assert_eq!(
        client
            .mcp_surface_refresh("/tmp/new-dead")
            .await
            .expect("dead"),
        McpSurfaceOutcome::SkippedDead
    );
    assert!(store.mcp_surface_dead_marked(&base, "/tmp/new-dead"));
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            "POST /api/experimental/mcp/uwuwu/connect?location%5Bdirectory%5D=/tmp/new-dead HTTP/1.1",
            "GET /api/mcp?location%5Bdirectory%5D=/tmp/new-dead HTTP/1.1",
        ],
        "первый контакт мёртвой через ручку — connect и подтверждающий GET"
    );
}

/// Пропуск помеченной локации — INFO `mcp_surface.location_skipped_dead`
/// и ноль WARN: WARN-лента не зажигается на каждом boot.
#[tokio::test]
async fn marked_skip_logs_info_and_no_warn() {
    let (_guard, logs) = trap_logs();
    let (base, _hits) = stub(vec![]);
    let store = fake();
    proven(&store, &base);
    store.mcp_surface_dead_mark(&base, "/tmp/wd");
    let client = client(base, store);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("skip"),
        McpSurfaceOutcome::SkippedDead
    );
    let logs = logs.lock().unwrap();
    let warns = logs.iter().filter(|(l, _)| l == "WARN").count();
    assert_eq!(warns, 0, "пропуск не пишет WARN: {logs:?}");
    assert!(
        logs.iter()
            .any(|(l, e)| l == "INFO" && e == "mcp_surface.location_skipped_dead"),
        "ожидалось INFO mcp_surface.location_skipped_dead: {logs:?}"
    );
}

/// Первый контакт мёртвой локации — ровно один WARN
/// `mcp_surface.location_dead_marked`.
#[tokio::test]
async fn first_dead_contact_logs_single_warn_marked() {
    let (_guard, logs) = trap_logs();
    let (base, _hits) = stub(vec![c404(), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base, store);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("first contact"),
        McpSurfaceOutcome::SkippedDead
    );
    let logs = logs.lock().unwrap();
    let warns: Vec<&LogRecord> = logs.iter().filter(|(l, _)| l == "WARN").collect();
    assert_eq!(warns.len(), 1, "ровно один WARN первого контакта: {logs:?}");
    assert_eq!(
        warns[0].1, "mcp_surface.location_dead_marked",
        "событие первого контакта: {logs:?}"
    );
}

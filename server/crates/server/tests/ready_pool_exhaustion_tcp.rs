//! Живой TCP-интеграционный тест readiness-пробы (#2491, NFT-1/UC-1): роутер
//! на 127.0.0.1, операторские GET /ready и /health сырым HTTP по проводу.
//! Пул размера 1 занят единственным коннектом — проба обязана ответить
//! 503 с причиной за бюджет, /health при этом остаётся 200; после
//! освобождения коннекта проба возвращается в 200. Дополняет oneshot-пины
//! роута в api/http.rs и живой 200 в wiki_route_pg: здесь важен именно
//! проводной путь и исчерпание пула, а не только роутер в памяти.
//! Прогон — server/ops/pg-test.sh / TEST_DATABASE_URL (скип без env
//! вне CI, паника под CI — стендовый паттерн репозитория).

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
/// Заглушка зеркала ui-роутов (#1531): стенд пробу БД не трогает UI.
#[allow(dead_code)]
mod ui {
    pub struct UiState {}
    pub fn router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
/// Заглушка зеркала web_ui-роутов (#2362).
#[allow(dead_code)]
mod web_ui {
    pub fn router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
/// Заглушка зеркала вложений (#2374).
#[allow(dead_code)]
mod ui_attachments {
    pub async fn serve_attachment() -> axum::response::Response {
        axum::http::StatusCode::NOT_FOUND.into_response()
    }
    use axum::response::IntoResponse as _;
}
/// Заглушка зеркала oauth (#2383): AppState держит IpLimiter.
#[allow(dead_code)]
mod oauth {
    pub type FileClientStore = oauth_as::store::MemoryStorage;
    pub fn admin_router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
    pub struct IpLimiter {}
    impl IpLimiter {
        pub fn new<T>(_limit: u32, _window_ms: u64, _clock: std::sync::Arc<T>) -> Self {
            Self {}
        }
    }
    pub mod support {
        pub struct FakeClock {}
        impl FakeClock {
            pub fn new(_start_ms: u64) -> Self {
                Self {}
            }
        }
    }
}
/// Заглушка зеркала login-роутов (#2366).
#[allow(dead_code)]
mod login {
    pub fn router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
/// Заглушка зеркала публичных роутов (#2446): стенд их не трогает.
#[allow(dead_code)]
mod public_docs {
    pub fn router() -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
#[allow(dead_code)]
#[path = "../src/api/http.rs"]
mod http_api;
#[allow(dead_code)]
mod search;

use search::support::pg_test;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;

// ——— захват событий отказа пробы (паттерн db_pool_checkout.rs) ———
// Проба /ready берёт коннект мимо db::checkout и логирует свой отказ
// тем же событием db.pool_checkout_failed с ctx="api.ready" — отдельный
// код от хелпера, поэтому эмиссия пинится здесь, а не только в Pg-пине
// хелпера (Common тест-ревью #2491).

#[derive(Clone, Debug, Default)]
struct ProbeEvent {
    event: String,
    ctx: String,
    error: String,
    wait_ms: Option<u64>,
    size: Option<u64>,
    max_size: Option<u64>,
    available: Option<u64>,
    waiting: Option<u64>,
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<ProbeEvent>>>);

static CAPTURE: OnceLock<Capture> = OnceLock::new();

fn capture() -> &'static Capture {
    CAPTURE.get_or_init(Capture::default)
}

fn init_subscriber() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(capture().clone()),
        )
        .expect("один глобальный subscriber на бинарник теста");
    });
}

#[derive(Default)]
struct Visitor {
    out: ProbeEvent,
}

fn parse_u64(s: &str) -> Option<u64> {
    s.trim().trim_matches('"').parse().ok()
}

impl Visitor {
    fn set_num(&mut self, name: &str, v: u64) {
        match name {
            "wait_ms" => self.out.wait_ms = Some(v),
            "size" => self.out.size = Some(v),
            "max_size" => self.out.max_size = Some(v),
            "available" => self.out.available = Some(v),
            "waiting" => self.out.waiting = Some(v),
            _ => {}
        }
    }
    fn set_str(&mut self, name: &str, v: &str) {
        match name {
            "event" => self.out.event = v.trim_matches('"').to_string(),
            "ctx" => self.out.ctx = v.trim_matches('"').to_string(),
            "error" => self.out.error = v.trim_matches('"').to_string(),
            _ => {
                if let Some(n) = parse_u64(v) {
                    self.set_num(name, n);
                }
            }
        }
    }
}

impl Visit for Visitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.set_str(field.name(), value);
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set_num(field.name(), value);
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        if value >= 0 {
            self.set_num(field.name(), value as u64);
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.set_str(field.name(), &format!("{value:?}"));
    }
}

impl<S> Layer<S> for Capture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut v = Visitor::default();
        event.record(&mut v);
        if v.out.event == "db.pool_checkout_failed" && v.out.ctx == "api.ready" {
            self.0.lock().expect("lock").push(v.out);
        }
    }
}

/// События пробы с данным вариантом ошибки (тесты бинарника параллельны,
/// поэтому совпадение — по error, а не по единственности).
fn probe_events(error: &str) -> Vec<ProbeEvent> {
    capture()
        .0
        .lock()
        .expect("lock")
        .iter()
        .filter(|e| e.error == error)
        .cloned()
        .collect()
}

fn state(wiki_db: Option<deadpool_postgres::Pool>) -> Arc<http_api::AppState> {
    Arc::new(http_api::AppState {
        mode: "observe",
        wiki_db,
        gate_cookie: None,
        login_password: None,
        web_login_limiter: Arc::new(oauth::IpLimiter {}),
        ui: None,
        attachments: None,
        oauth: None,
    })
}

/// Сырой HTTP/1.1 по настоящему TCP: метод, путь → (статус, тело, elapsed).
async fn raw_http(port: u16, method: &str, path: &str) -> (u16, String, Duration) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect к стенду");
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.expect("запрос");
    let mut raw = String::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
            .await
            .expect("ответ стенда в бюджете чтения")
            .expect("чтение ответа");
        if n == 0 {
            break;
        }
        raw.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    let status: u16 = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("статус-строка ответа: {raw:.200}"));
    let body = raw.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
    (status, body, started.elapsed())
}

async fn serve_on_tcp(app: axum::Router) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind стенда");
    let port = listener.local_addr().expect("addr стенда").port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, handle)
}

/// Уборка стенда и на панике ассерта (Low тест-ревью #2491): сервер
/// прерывается, изолированная БД сносится; Drop — страховочный путь
/// паники, штатный путь — явный cleanup().await в конце теста.
struct StandGuard {
    pg: Option<search::support::PgTest>,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl StandGuard {
    fn new(pg: search::support::PgTest, server: tokio::task::JoinHandle<()>) -> Self {
        Self {
            pg: Some(pg),
            server: Some(server),
        }
    }
    fn server_only(server: tokio::task::JoinHandle<()>) -> Self {
        Self {
            pg: None,
            server: Some(server),
        }
    }
    async fn cleanup(mut self) {
        self.stop_server();
        if let Some(pg) = self.pg.take() {
            pg.cleanup().await;
        }
    }
    fn stop_server(&mut self) {
        if let Some(handle) = self.server.take() {
            handle.abort();
        }
    }
}

impl Drop for StandGuard {
    fn drop(&mut self) {
        self.stop_server();
        if let Some(pg) = self.pg.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    pg.cleanup().await;
                });
            }
        }
    }
}

fn size_one_pool(url: &str) -> deadpool_postgres::Pool {
    let mut cfg = deadpool_postgres::Config::new();
    cfg.url = Some(url.to_string());
    cfg.builder(tokio_postgres::NoTls)
        .expect("pool builder")
        .max_size(1)
        // Как продовый open_pool (#2448): wait_timeout 15 с. Проба /ready
        // обязана отвечать по своему бюджету 3 с, а не ждать пул целиком.
        .wait_timeout(Some(Duration::from_secs(15)))
        .runtime(deadpool_postgres::Runtime::Tokio1)
        .build()
        .expect("size-1 pool")
}

// Таксономия reason пробы /ready (#2491): checkout_timeout,
// checkout_closed и наблюдаемый checkout_backend (мёртвый DSN) запинены
// точно в тестах ниже. probe_query_failed (SELECT 1 упал после успешного
// checkout) и budget_exceeded (конверт 3 с) точно не воспроизводятся без
// промежуточного прокси с задержкой/обрывом SELECT — они остаются на
// уровне множества в юнит-пине мёртвого DSN api/http.rs; это принятая
// граница, не пробел покрытия достижимых ветвей.

/// Стенд с исчерпанным пулом размера 1: единственный коннект у держателя
/// (сценарий инцидента #2448). None — PG-env не задан (скип по паттерну).
async fn exhausted_stand(
    label: &str,
) -> Option<(
    StandGuard,
    deadpool_postgres::Pool,
    u16,
    deadpool_postgres::Object,
)> {
    let pg = pg_test(label).await?;
    let pool = size_one_pool(&pg.url);
    let holder = pool.get().await.expect("держатель взял коннект");
    let (port, server) = serve_on_tcp(http_api::router(state(Some(pool.clone())))).await;
    Some((StandGuard::new(pg, server), pool, port, holder))
}

/// #2491: исчерпание пула видно по проводу — /ready 503 с точной причиной
/// checkout_timeout внутри бюджета пробы, без секретов в теле; отказ
/// пробы оставляет событие db.pool_checkout_failed с ctx api.ready.
#[tokio::test]
async fn ready_probe_is_503_checkout_timeout_within_budget_and_logs_failed_event() {
    // Arrange
    init_subscriber();
    let Some((stand, pool, port, _holder)) = exhausted_stand("ready-timeout").await else {
        return;
    };

    // Act
    let (status, body, elapsed) = raw_http(port, "GET", "/ready").await;

    // Assert: 503, точная причина, бюджет <4 с (конверт 3 с + допуск
    // планировщика), без DSN и адреса сервера в теле.
    assert_eq!(status, 503, "/ready при занятом пуле: {body}");
    assert!(
        body.contains("\"reason\":\"checkout_timeout\""),
        "точная причина пробы: {body}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "проба уложилась в бюджет: {elapsed:?}"
    );
    assert!(
        !body.contains("postgres://") && !body.contains("127.0.0.1"),
        "тело пробы без секретов и адреса: {body}"
    );
    // Эмиссия лога самой пробы (Common тест-ревью): событие с полями
    // снимка пула, ошибка одним словом timeout.
    let events = probe_events("timeout");
    assert!(
        !events.is_empty(),
        "проба обязана залогировать db.pool_checkout_failed/api.ready"
    );
    let e = &events[events.len() - 1];
    assert_eq!(e.event, "db.pool_checkout_failed");
    assert_eq!(e.ctx, "api.ready");
    assert_eq!(e.size, Some(1), "снимок после timeout_get: {e:?}");
    assert_eq!(e.max_size, Some(1), "снимок после timeout_get: {e:?}");
    assert_eq!(e.available, Some(0), "снимок после timeout_get: {e:?}");
    assert!(
        e.wait_ms.unwrap_or(0) >= 1_000,
        "wait_ms пробы ~2 с (wait-таймаут пробы): {e:?}"
    );

    pool.close();
    stand.cleanup().await;
}

/// #2491: /health остаётся liveness — 200 и прежнее тело, пока пул занят.
#[tokio::test]
async fn health_stays_200_liveness_when_pool_is_exhausted() {
    // Arrange
    let Some((stand, pool, port, _holder)) = exhausted_stand("ready-health").await else {
        return;
    };

    // Act
    let (status, body, _) = raw_http(port, "GET", "/health").await;

    // Assert
    assert_eq!(status, 200, "/health при занятом пуле: {body}");
    assert!(body.contains("uwuwu-server"), "liveness тело: {body}");
    assert!(
        !body.contains("ready"),
        "liveness не дублирует пробу: {body}"
    );

    pool.close();
    stand.cleanup().await;
}

/// #2491: освобождение коннекта возвращает /ready в 200 без рестарта;
/// повторные пробы идемпотентны.
#[tokio::test]
async fn ready_recovers_200_after_holder_releases_and_repeats() {
    // Arrange
    let Some((stand, pool, port, holder)) = exhausted_stand("ready-recover").await else {
        return;
    };

    // Act: держатель отпустил коннект — рестарт не нужен.
    drop(holder);
    let (status, body, _) = raw_http(port, "GET", "/ready").await;

    // Assert
    assert_eq!(status, 200, "/ready после освобождения: {body}");
    assert!(body.contains("\"ready\":true"), "тело готовности: {body}");
    let (status, _, _) = raw_http(port, "GET", "/ready").await;
    assert_eq!(status, 200, "повторная /ready идемпотентна");

    pool.close();
    stand.cleanup().await;
}

/// #2491: закрытый пул — точный 503 checkout_closed (+ событие пробы).
#[tokio::test]
async fn ready_closed_pool_is_503_checkout_closed_exact() {
    // Arrange
    init_subscriber();
    let Some(pg) = pg_test("ready-closed").await else {
        return;
    };
    let pool = size_one_pool(&pg.url);
    pool.close();
    let (port, server) = serve_on_tcp(http_api::router(state(Some(pool.clone())))).await;
    let stand = StandGuard::new(pg, server);

    // Act
    let (status, body, elapsed) = raw_http(port, "GET", "/ready").await;

    // Assert
    assert_eq!(status, 503, "/ready на закрытом пуле: {body}");
    assert!(
        body.contains("\"reason\":\"checkout_closed\""),
        "точная причина закрытого пула: {body}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "проба уложилась в бюджет: {elapsed:?}"
    );
    assert!(
        !probe_events("closed").is_empty(),
        "проба закрытого пула логирует db.pool_checkout_failed/api.ready"
    );

    stand.cleanup().await;
}

/// #2491: мёртвый DSN (порт отклоняет соединения) — точный наблюдаемый
/// 503 checkout_backend внутри бюджета; перестановка меток timeout/backend
/// этим пином краснеет (Common тест-ревью).
#[tokio::test]
async fn ready_dead_dsn_is_503_checkout_backend_exact() {
    // Arrange: DSN того же стенда, но порт 1 — соединения отклоняются.
    init_subscriber();
    let Some(pg) = pg_test("ready-dead").await else {
        return;
    };
    let dead_url = {
        let at = pg.url.rfind('@').expect("DSN с @");
        format!("{}@127.0.0.1:1/postgres", &pg.url[..at])
    };
    let pool = size_one_pool(&dead_url);
    let (port, server) = serve_on_tcp(http_api::router(state(Some(pool.clone())))).await;
    let stand = StandGuard::new(pg, server);

    // Act
    let (status, body, elapsed) = raw_http(port, "GET", "/ready").await;

    // Assert
    assert_eq!(status, 503, "/ready при мёртвом DSN: {body}");
    assert!(
        body.contains("\"reason\":\"checkout_backend\""),
        "точная наблюдаемая причина мёртвого DSN: {body}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "проба уложилась в бюджет: {elapsed:?}"
    );
    assert!(
        !probe_events("backend").is_empty(),
        "проба мёртвого DSN логирует db.pool_checkout_failed/api.ready"
    );

    pool.close();
    stand.cleanup().await;
}

/// #2491: проба только GET — POST получает 405.
#[tokio::test]
async fn post_ready_is_405() {
    // Arrange
    let (port, server) = serve_on_tcp(http_api::router(state(None))).await;
    let stand = StandGuard::server_only(server);

    // Act
    let (status, _, _) = raw_http(port, "POST", "/ready").await;

    // Assert
    assert_eq!(status, 405, "POST /ready не поддержан");

    stand.cleanup().await;
}

/// #2491: memory-режим по проводу — честный 503 `not_configured`
/// на /ready при неизменном 200 /health (без гейта и БД).
#[tokio::test]
async fn ready_probe_over_tcp_in_memory_mode_is_honest_503() {
    // Arrange
    let (port, server) = serve_on_tcp(http_api::router(state(None))).await;
    let stand = StandGuard::server_only(server);

    // Act
    let (status, body, _) = raw_http(port, "GET", "/ready").await;

    // Assert
    assert_eq!(status, 503, "/ready без пула: {body}");
    assert!(body.contains("\"not_configured\""), "причина: {body}");
    let (status, _, _) = raw_http(port, "GET", "/health").await;
    assert_eq!(status, 200, "/health в memory-режиме");

    stand.cleanup().await;
}

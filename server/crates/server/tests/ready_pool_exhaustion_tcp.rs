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
#[allow(dead_code)]
#[path = "../src/api/http.rs"]
mod http_api;
#[allow(dead_code)]
mod search;

use search::support::pg_test;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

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

async fn serve_on_tcp(app: axum::Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind стенда");
    let port = listener.local_addr().expect("addr стенда").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    port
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

/// #2491: исчерпание пула видно по проводу — /ready 503 с причиной
/// `checkout_timeout` внутри бюджета пробы при живом /health 200;
/// освобождение коннекта возвращает пробу в 200 (восстановление без
/// рестарта), повторные пробы идемпотентны, POST на пробе — 405.
#[tokio::test]
async fn ready_probe_over_tcp_distinguishes_pool_exhaustion_and_recovers() {
    // Arrange: изолированная БД стенда + пул размера 1, единственный
    // коннект занят держателем (сценарий инцидента #2448).
    let Some(pg) = pg_test("ready-stand").await else {
        return;
    };
    let pool = size_one_pool(&pg.url);
    let _holder = pool.get().await.expect("держатель взял коннект");
    let port = serve_on_tcp(http_api::router(state(Some(pool.clone())))).await;

    // Act: операторская проба при исчерпанном пуле.
    let (status, body, elapsed) = raw_http(port, "GET", "/ready").await;

    // Assert: 503 с причиной внутри бюджета <4 с (конверт 3 с + допуск
    // планировщика), без DSN и адреса сервера в теле.
    assert_eq!(status, 503, "/ready при занятом пуле: {body}");
    assert!(
        body.contains("\"checkout_timeout\""),
        "причина пробы: {body}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "проба уложилась в бюджет: {elapsed:?}"
    );
    assert!(
        !body.contains("postgres://") && !body.contains("127.0.0.1"),
        "тело пробы без секретов и адреса: {body}"
    );
    // /health — liveness: при мёртвом для пробы пуле остаётся 200.
    let (status, body, _) = raw_http(port, "GET", "/health").await;
    assert_eq!(status, 200, "/health при занятом пуле: {body}");
    assert!(body.contains("uwuwu-server"), "liveness тело: {body}");

    // Act: держатель отпустил коннект — рестарт не нужен.
    drop(_holder);
    let (status, body, _) = raw_http(port, "GET", "/ready").await;
    assert_eq!(status, 200, "/ready после освобождения: {body}");
    assert!(body.contains("\"ready\":true"), "тело готовности: {body}");
    // Повторная проба идемпотентна.
    let (status, _, _) = raw_http(port, "GET", "/ready").await;
    assert_eq!(status, 200, "повторная /ready");
    // Exploratory-негатив: проба только GET.
    let (status, _, _) = raw_http(port, "POST", "/ready").await;
    assert_eq!(status, 405, "POST /ready не поддержан");

    pool.close();
    pg.cleanup().await;
}

/// #2491: memory-режим по проводу — честный 503 `not_configured`
/// на /ready при неизменном 200 /health (без гейта и БД).
#[tokio::test]
async fn ready_probe_over_tcp_in_memory_mode_is_honest_503() {
    // Arrange
    let port = serve_on_tcp(http_api::router(state(None))).await;

    // Act
    let (status, body, _) = raw_http(port, "GET", "/ready").await;

    // Assert
    assert_eq!(status, 503, "/ready без пула: {body}");
    assert!(body.contains("\"not_configured\""), "причина: {body}");
    let (status, _, _) = raw_http(port, "GET", "/health").await;
    assert_eq!(status, 200, "/health в memory-режиме");
}

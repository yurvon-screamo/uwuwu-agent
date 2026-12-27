//! Пробы публичного эндпоинта `GET /queue/analys/{project_id}` по проводу
//! (uwuwu#3250, UC-А1/NFT-А1): контракт JSON, отсутствие имён и
//! содержимого строк, неразличимый 404.

use super::http::AppState;
use super::public_queue::router;
use crate::clock::SystemClock;
use crate::mockhub::MemoryHub;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use uwuwu_domain::Status;
use uwuwu_usecase::{AnalysQueueBoard, AnalysQueueUseCase, TaskBoardRepo};

const PUBLIC_ID: &str = "qwertyuiopasdfghjk";
const BOARD: &str = "Задачи uwuwu";
const SECRET_TITLE: &str = "Секретный тайтл строки";

async fn row(hub: &MemoryHub, title: &str, status: Status) -> u64 {
    let n = hub
        .create_issue(BOARD, "uwuwu", title, "секретное тело", Some("feature"))
        .await
        .expect("create");
    hub.set_status(BOARD, n, status).await.expect("status");
    n
}

/// Хост-носитель с двумя строками в Analys, «⏰»-строкой и Todo-строкой.
async fn hub_with_rows() -> (Arc<MemoryHub>, u64, u64) {
    let hub = Arc::new(MemoryHub::from_env());
    let a = row(&hub, SECRET_TITLE, Status::Analys).await;
    let b = row(&hub, "Вторая строка", Status::Analys).await;
    row(&hub, "⏰ Крон утренний", Status::Analys).await;
    row(&hub, "Уже в работе", Status::Todo).await;
    (hub, a, b)
}

fn app(hub: Option<Arc<MemoryHub>>) -> axum::Router {
    let queue = hub.map(|hub| {
        Arc::new(AnalysQueueUseCase {
            board: hub.clone(),
            boards: vec![AnalysQueueBoard {
                public_id: PUBLIC_ID.into(),
                board: BOARD.into(),
            }],
            clock: Arc::new(SystemClock),
        })
    });
    router().with_state(Arc::new(AppState {
        mode: "observe",
        wiki_db: None,
        gate_cookie: None,
        login_password: None,
        web_login_limiter: Arc::new(super::oauth::IpLimiter::new(
            10,
            15 * 60_000,
            Arc::new(super::oauth::support::FakeClock::new(0)),
        )),
        ui: None,
        attachments: None,
        oauth: None,
        analys_queue: queue,
    }))
}

async fn get(app: axum::Router, path: &str) -> (StatusCode, Option<String>, serde_json::Value) {
    let res = app
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let cache = res
        .headers()
        .get(header::CACHE_CONTROL)
        .map(|v| v.to_str().unwrap().to_string());
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    (status, cache, json)
}

/// Детектор получает очередь: ID, номера строк, время — без имён и тел.
#[tokio::test]
async fn queue_by_public_id_carries_only_numbers_and_times() {
    let (hub, a, b) = hub_with_rows().await;
    let (status, cache, json) = get(app(Some(hub)), &format!("/queue/analys/{PUBLIC_ID}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(json["project_id"], PUBLIC_ID);
    assert!(json["generated_at_ms"].as_u64().unwrap() > 1_700_000_000_000);
    let numbers: Vec<u64> = json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            assert_eq!(
                r.as_object().unwrap().len(),
                2,
                "только number и updated_at_ms"
            );
            r["number"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(numbers, vec![a, b], "отсортированы по номеру");
    let text = json.to_string();
    assert!(!text.contains(SECRET_TITLE) && !text.contains("секретное тело"));
    assert!(!text.contains("uwuwu") && !text.contains(BOARD));
}

/// Имя проекта, неизвестный ID, memory-стенд — одинаковый 404.
#[tokio::test]
async fn unknown_id_project_name_and_memory_stand_are_indistinguishable_404() {
    let (hub, _, _) = hub_with_rows().await;
    let stand = app(Some(hub));
    let paths = [
        "/queue/analys/uwuwu".to_string(),
        format!("/queue/analys/{PUBLIC_ID}x"),
        format!("/queue/analys/{}", PUBLIC_ID.to_uppercase()),
    ];
    for path in &paths {
        let (status, cache, json) = get(stand.clone(), path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert_eq!(json, serde_json::json!({ "error": "not_found" }), "{path}");
    }
    let (status, _, json) = get(app(None), &format!("/queue/analys/{PUBLIC_ID}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json, serde_json::json!({ "error": "not_found" }));
}

/// Строка ушла из Analys — следующее чтение её не несёт.
#[tokio::test]
async fn row_leaving_analys_disappears_from_next_snapshot() {
    let (hub, a, b) = hub_with_rows().await;
    let app = app(Some(hub.clone()));
    let path = format!("/queue/analys/{PUBLIC_ID}");
    let (_, _, before) = get(app.clone(), &path).await;
    assert_eq!(before["rows"].as_array().unwrap().len(), 2);
    hub.set_status(BOARD, a, Status::Todo).await.expect("ушла");
    let (status, _, after) = get(app, &path).await;
    assert_eq!(status, StatusCode::OK);
    let numbers: Vec<u64> = after["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["number"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, vec![b]);
}

/// Сбой чтения доски — отличимый 503 (ревью кода #3250): «очередь
/// недоступна» не сливается с «очередь пуста»; неизвестный ID на том же
/// упавшем носителе остаётся неразличимым 404.
#[tokio::test]
async fn board_read_failure_is_503_distinct_from_unknown_id_404() {
    let hub = Arc::new(MemoryHub::from_env());
    row(&hub, SECRET_TITLE, Status::Analys).await;
    hub.set_fail_read_board(true);
    let app = app(Some(hub));
    let (status, cache, json) = get(app.clone(), &format!("/queue/analys/{PUBLIC_ID}")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(json, serde_json::json!({ "error": "unavailable" }));
    let (status, _, json) = get(app, "/queue/analys/uwuwu").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json, serde_json::json!({ "error": "not_found" }));
}

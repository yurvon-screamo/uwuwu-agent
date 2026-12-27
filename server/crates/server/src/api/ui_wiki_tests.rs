//! Пробы эндпоинтов вики-UI (#2414) на in-memory WikiRepo: allowlist,
//! DTO чтения, гонки по sha, создание, перемещение, удаление.
//! PostgreSQL-пул — ленивый dummy: вики-хендлеры доску не читают.

use super::super::ui_wiki_testwiki_tests::MemoryWiki;
use crate::api::test_support::{
    blob_limits, blob_usecase, models_fixture, StubCronState, StubSessions, StubState,
};
use crate::api::ui::UiState;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use std::sync::Arc;
use tower::ServiceExt;
use uwuwu_usecase::{Clock, CronUseCase, SessionRouter, TaskWriteUseCase};

pub(crate) fn stand(wiki: Arc<MemoryWiki>) -> axum::Router {
    let pool = crate::db::open_pool("postgres://127.0.0.1:1/wiki_ui_tests").expect("lazy pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool,
        vec![("uwuwu".into(), "Задачи uwuwu".into())],
    ));
    let clock: Arc<dyn Clock> = Arc::new(crate::clock::SystemClock);
    let sessions = Arc::new(SessionRouter::uniform(Arc::new(StubSessions)));
    let writer = Arc::new(TaskWriteUseCase {
        board: pg.clone(),
        fields: pg.clone(),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: clock.clone(),
        state: Arc::new(StubState::default()),
    });
    let crons = Arc::new(CronUseCase::new(
        wiki.clone(),
        sessions.clone(),
        clock,
        Arc::new(models_fixture()),
        Default::default(),
        7,
        Arc::new(StubCronState::default()),
    ));
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
        store,
        pg.clone(),
        blob_limits(),
        "https://example.test".into(),
    ));
    let ui_state = Arc::new(UiState {
        pg,
        writer,
        sessions,
        wiki,
        crons,
        attachments: att.clone(),
        blobs: blob_usecase(),
        secrets: crate::api::test_support::secrets_usecase(),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
    });
    let state = Arc::new(crate::api::http::AppState {
        mode: "test",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
            10,
            900_000,
            Arc::new(crate::clock::SystemClock),
        )),
        ui: Some(ui_state),
        attachments: Some(att),
        oauth: None,
        analys_queue: None,
    });
    crate::api::http::router(state)
}

pub(crate) async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", "oc_gate=test-hash");
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let res = app
        .clone()
        .oneshot(
            req.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .expect("service");
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn wiki_read_allowlist_and_dto() {
    let app = stand(Arc::new(MemoryWiki::seeded()));
    let (st, v) = call(&app, "GET", "/api/wiki/docs/Projects/uwuwu/Guide", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["title"], "Старое");
    assert_eq!(v["blob_sha"], "sha-1");
    assert_eq!(v["updated"], "L");
    assert!(
        v["body"].as_str().expect("body").starts_with("# Тело"),
        "{v}"
    );
    let (st, _) = call(&app, "GET", "/api/wiki/docs/Projects/unknown/X", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = call(&app, "GET", "/api/wiki/docs/person/README", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = call(&app, "GET", "/api/wiki/docs?prefix=Experience", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = call(&app, "GET", "/api/wiki/docs?prefix=person", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

/// S9 #2508: дата документа — фиксированный UTC+9 в месте рождения;
/// граница полуночи пинится: 15:00Z = 00:00 следующих суток в UTC+9.
#[test]
fn format_updated_ru_pins_utc9_midnight() {
    use crate::api::ui_dates::format_updated_ru;
    assert_eq!(format_updated_ru("2026-01-01T15:00:00Z"), "02.01 00:00");
    assert_eq!(
        format_updated_ru("2026-01-01T00:00:00+09:00"),
        "01.01 00:00"
    );
    assert_eq!(format_updated_ru("2026-12-12 14:20:00"), "12.12 23:20");
    assert_eq!(format_updated_ru("2026-12-12"), "12.12");
    assert_eq!(format_updated_ru(""), "");
    assert_eq!(format_updated_ru("L"), "L");
}

//! Пины REST-контура секретов (#2507 срез 2): гейт, кодировки PUT,
//! список без значений, reveal с no-store, round-trip ключа.

use crate::api::test_support::{
    blob_usecase, models_fixture, secrets_usecase, StubCronState, StubSessions, StubState, StubWiki,
};
use crate::api::ui::UiState;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use uwuwu_usecase::{Clock, CronUseCase, SecretsUseCase, SessionRouter, TaskWriteUseCase};

const TRAP: &str = "значение-ловушка-2507";

fn stand(secrets: Arc<SecretsUseCase>) -> axum::Router {
    let pool = crate::db::open_pool("postgres://127.0.0.1:1/secrets_ui_tests").expect("lazy pool");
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
        state: Arc::new(StubState),
    });
    let crons = Arc::new(CronUseCase::new(
        Arc::new(StubWiki),
        sessions.clone(),
        clock,
        Arc::new(models_fixture()),
        Default::default(),
        7,
        Arc::new(StubCronState::default()),
    ));
    let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
        Arc::new(crate::s3::MemoryBlobStore::default()),
        pg.clone(),
        crate::api::test_support::blob_limits(),
        "https://example.test".into(),
    ));
    let ui_state = Arc::new(UiState {
        pg,
        writer,
        sessions,
        wiki: Arc::new(StubWiki),
        crons,
        attachments: att.clone(),
        blobs: blob_usecase(),
        secrets,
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
    });
    crate::api::http::router(state)
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    cookie: bool,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if cookie {
        req = req.header("cookie", "oc_gate=test-hash");
    }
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
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("body");
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call_ok(app: &axum::Router, method: &str, uri: &str, body: Option<Value>) -> Value {
    let (st, _, v) = call(app, method, uri, body, true).await;
    assert_eq!(st, StatusCode::OK, "{method} {uri}: {v}");
    v
}

#[tokio::test]
async fn gate_covers_all_routes() {
    let app = stand(secrets_usecase());
    for (method, uri, body) in [
        ("GET", "/api/projects/uwuwu/secrets", None),
        (
            "PUT",
            "/api/projects/uwuwu/secrets/k",
            Some(json!({ "value": "x" })),
        ),
        ("DELETE", "/api/projects/uwuwu/secrets/k", None),
        ("GET", "/api/projects/uwuwu/secrets/k/reveal", None),
    ] {
        let (st, _, _) = call(&app, method, uri, body, false).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
}

#[tokio::test]
async fn crud_partial_put_and_reveal() {
    let app = stand(secrets_usecase());
    let created = call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": TRAP, "description": "Токен стенда" })),
    )
    .await;
    assert_eq!(created["existed"], false);
    assert_eq!(created["description"], "Токен стенда");
    assert!(
        !created.to_string().contains(TRAP),
        "эхо значения: {created}"
    );

    let list = call_ok(&app, "GET", "/api/projects/uwuwu/secrets", None).await;
    assert_eq!(list["secrets"][0]["key"], "api_token");
    assert_eq!(list["secrets"][0]["description"], "Токен стенда");
    assert!(
        !list.to_string().contains(TRAP),
        "значение в списке: {list}"
    );

    // Только описание: значение сохранено.
    call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "description": "Новое описание" })),
    )
    .await;
    let (_, _, revealed) = call(
        &app,
        "GET",
        "/api/projects/uwuwu/secrets/api_token/reveal",
        None,
        true,
    )
    .await;
    assert_eq!(revealed["value"], TRAP);

    // Только значение: описание сохранено; null-поля — «не трогать».
    let again = call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": "второе", "description": null })),
    )
    .await;
    assert_eq!(again["description"], "Новое описание");
    call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": null, "description": null })),
    )
    .await;

    // Пустое описание очищает; пустое значение — 400.
    let cleared = call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "description": "" })),
    )
    .await;
    assert_eq!(cleared["description"], Value::Null);
    let (st, _, _) = call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": "" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Без значения на отсутствующий ключ — 404.
    let (st, _, _) = call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/absent_key",
        Some(json!({ "description": "d" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn reveal_headers_and_absent_cases() {
    let app = stand(secrets_usecase());
    call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/k",
        Some(json!({ "value": TRAP })),
    )
    .await;
    let (st, headers, v) = call(
        &app,
        "GET",
        "/api/projects/uwuwu/secrets/k/reveal",
        None,
        true,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(v["value"], TRAP);

    for (method, uri, body) in [
        ("GET", "/api/projects/uwuwu/secrets/nope/reveal", None),
        ("DELETE", "/api/projects/uwuwu/secrets/nope", None),
        ("GET", "/api/projects/unknown/secrets", None),
    ] {
        let (st, _, _) = call(&app, method, uri, body, true).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{method} {uri}");
    }
    let (st, _, _) = call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/a%3Ab",
        Some(json!({ "value": "x" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "двоеточие в ключе");
}

#[tokio::test]
async fn missing_and_broken_backends_are_503() {
    for uc in [
        SecretsUseCase::missing(vec!["uwuwu".into()]),
        SecretsUseCase::broken("redb open: битый".into(), vec!["uwuwu".into()]),
    ] {
        let app = stand(Arc::new(uc));
        let (st, _, v) = call(&app, "GET", "/api/projects/uwuwu/secrets", None, true).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    }
}

/// Ключ в пути percent-encoded (#2507 Low): кириллица ходит round-trip.
#[tokio::test]
async fn cyrillic_key_round_trip() {
    let app = stand(secrets_usecase());
    let enc = "%D0%BF%D0%B0%D1%80%D0%BE%D0%BB%D1%8C-%D1%81%D1%82%D0%B5%D0%BD%D0%B4%D0%B0";
    let uri = format!("/api/projects/uwuwu/secrets/{enc}");
    call_ok(
        &app,
        "PUT",
        &uri,
        Some(json!({ "value": TRAP, "description": "стенд" })),
    )
    .await;
    let list = call_ok(&app, "GET", "/api/projects/uwuwu/secrets", None).await;
    assert_eq!(list["secrets"][0]["key"], "пароль-стенда");
    let (_, _, revealed) = call(&app, "GET", &format!("{uri}/reveal"), None, true).await;
    assert_eq!(revealed["value"], TRAP);
    let deleted = call_ok(&app, "DELETE", &uri, None).await;
    assert_eq!(deleted["deleted"], true);
    let (st, _, _) = call(&app, "DELETE", &uri, None, true).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

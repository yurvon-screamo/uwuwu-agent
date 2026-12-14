//! PG-интеграционные тесты маршрута артефакта GET /wiki/<slug> (uwuwu#2277):
//! живой док 200, ?rev= живая/удалённая/неизвестная ревизии, diff ?from=&to=,
//! половинчатый diff — 400, гейт только кука oc_gate (#2318).

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
/// Заглушка зеркала ui-роутов (#1531): тесты маршрута вики UI не трогают.
#[allow(dead_code)]
mod ui {
    pub struct UiState {}
    pub fn router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
/// Заглушка зеркала web_ui-роутов (#2362): тесты маршрута вики UI не трогают.
#[allow(dead_code)]
mod web_ui {
    pub fn router(
        _state: std::sync::Arc<super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::http_api::AppState>> {
        axum::Router::new()
    }
}
/// Заглушка зеркала вложений (#2374): тесты маршрута вики их не трогают.
#[allow(dead_code)]
mod ui_attachments {
    pub async fn serve_attachment() -> axum::response::Response {
        axum::http::StatusCode::NOT_FOUND.into_response()
    }
    use axum::response::IntoResponse as _;
}
/// Заглушка зеркала oauth (#2383): AppState держит IpLimiter, тесты
/// маршрута вики лимитер не дёргают — конструктор пустой.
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
/// Заглушка зеркала login-роутов (#2366): тесты маршрута вики UI не трогают.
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

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use search::support::pg_test;
use std::sync::Arc;
use tower::ServiceExt;

const SLUG: &str = "Projects/uwuwu/Route";
const REV1: &str = "1111111111111111111111111111111111111111";
const REV2: &str = "2222222222222222222222222222222222222222";
const REV_DEL: &str = "3333333333333333333333333333333333333333";

async fn seeded_app() -> Option<(axum::Router, search::support::PgTest)> {
    let pg = pg_test("wiki-route").await?;
    let client = pg.pool.get().await.expect("client");
    client
        .execute(
            "INSERT INTO wiki_docs (slug, content, doc_hash) VALUES ($1, $2, $3)",
            &[
                &SLUG,
                &"# Route v2\n",
                &"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ],
        )
        .await
        .expect("seed doc");
    for (rev, content) in [
        (REV1, Some("# Route v1\n")),
        (REV2, Some("# Route v2\n")),
        (REV_DEL, None),
    ] {
        client
            .execute(
                "INSERT INTO wiki_doc_revisions (rev, slug, op, content) VALUES ($1, $2, 'write', $3)",
                &[&rev, &SLUG, &content],
            )
            .await
            .expect("seed revision");
    }
    drop(client);
    let state = Arc::new(http_api::AppState {
        mode: "observe",
        wiki_db: Some(pg.pool.clone()),
        gate_cookie: Some(Arc::new("oc_gate=xyz".into())),
        login_password: None,
        web_login_limiter: Arc::new(oauth::IpLimiter {}),
        ui: None,
        attachments: None,
        oauth: None,
    });
    Some((http_api::router(state), pg))
}

async fn get(app: &axum::Router, uri: &str, with_cookie: bool) -> (StatusCode, String, String) {
    let mut req = Request::builder().uri(uri);
    if with_cookie {
        req = req.header("cookie", "oc_gate=xyz");
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let ctype = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, ctype, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn live_doc_200_with_cookie_and_bearer_header_alone_is_401() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, ctype, body) = get(&app, &format!("/wiki/{SLUG}"), true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(ctype.contains("text/markdown"), "{ctype}");
    assert_eq!(body, "# Route v2\n");

    // Bearer-заголовок без куки гейт не открывает (#2318).
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/wiki/{SLUG}"))
                .header("authorization", "Bearer s3cret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Кука гейта среди прочих.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/wiki/{SLUG}"))
                .header("cookie", "other=1; oc_gate=xyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let (status, _, body) = get(&app, &format!("/wiki/{SLUG}"), false).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        !body.contains("Route v2"),
        "без гейта тело не отдаётся: {body}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn rev_live_deleted_and_missing() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, _, body) = get(&app, &format!("/wiki/{SLUG}?rev={REV1}"), true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "# Route v1\n");

    let (status, _, body) = get(&app, &format!("/wiki/{SLUG}?rev={REV_DEL}"), true).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("delete"), "ревизия-удаление названа: {body}");

    let (status, _, body) = get(
        &app,
        &format!("/wiki/{SLUG}?rev=9999999999999999999999999999999999999999"),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("unknown revision"), "{body}");
    pg.cleanup().await;
}

#[tokio::test]
async fn diff_between_revisions_and_half_query_400() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, _, body) = get(&app, &format!("/wiki/{SLUG}?from={REV1}&to={REV2}"), true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("-# Route v1"), "{body}");
    assert!(body.contains("+# Route v2"), "{body}");

    let (status, _, body) = get(&app, &format!("/wiki/{SLUG}?from={REV1}"), true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("both"), "{body}");

    let (status, _, body) = get(&app, "/wiki/Projects/uwuwu/НетТакого", true).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("unknown slug"), "{body}");
    pg.cleanup().await;
}

/// Diff от ревизии-удаления: старая сторона пуста, ответ — чистые
/// добавления; неизвестная ревизия в ?from= названа в отказе, а не
/// молча принята за пустой текст.
#[tokio::test]
async fn diff_from_deleted_rev_is_additions_and_unknown_from_is_named() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, _, body) = get(
        &app,
        &format!("/wiki/{SLUG}?from={REV_DEL}&to={REV2}"),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("+# Route v2"), "{body}");
    assert!(
        !body.contains("-# Route"),
        "от пустой стороны нечего удалять: {body}"
    );

    let unknown = "9999999999999999999999999999999999999999";
    let (status, _, body) = get(
        &app,
        &format!("/wiki/{SLUG}?from={unknown}&to={REV2}"),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body.contains("unknown revision") && body.contains(unknown),
        "неизвестная from-ревизия названа в отказе: {body}"
    );
    pg.cleanup().await;
}

/// #2491 NFT-1: живая БД — GET /ready отвечает 200 {"ready":true}
/// без гейта; /health при этом прежний liveness.
#[tokio::test]
async fn ready_live_db_is_200() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, _, body) = get(&app, "/ready", false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).expect("json ready");
    assert_eq!(json["ready"], true);
    let (status, _, body) = get(&app, "/health", false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pg.cleanup().await;
}

/// ?rev= на несуществующем слаге — 404 с названной причиной, не тело дока.
#[tokio::test]
async fn rev_on_unknown_slug_is_404() {
    let Some((app, pg)) = seeded_app().await else {
        return;
    };
    let (status, _, body) = get(
        &app,
        &format!("/wiki/Projects/uwuwu/НетТакого?rev={REV1}"),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body.contains("unknown revision") && body.contains(REV1) && body.contains("НетТакого"),
        "причина, значение rev и slug названы в отказе: {body}"
    );
    pg.cleanup().await;
}

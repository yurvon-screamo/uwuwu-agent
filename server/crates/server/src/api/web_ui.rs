//! Статика wasm-UI с корня (#2362): index/js/wasm вшиты в бинарь
//! (dist задаёт UWUWU_UI_DIST при сборке, без него — placeholder из
//! build.rs). Статика не гейтится: секретов в коде нет, данные —
//! за /api/* под кукой oc_gate (#2318) как раньше.

use super::http::{gate_ok, AppState};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::sync::Arc;

const INDEX: &[u8] = include_bytes!(concat!(env!("UWUWU_UI_DIST"), "/index.html"));
const JS: &[u8] = include_bytes!(concat!(env!("UWUWU_UI_DIST"), "/uwuwu_ui.js"));
const WASM: &[u8] = include_bytes!(concat!(env!("UWUWU_UI_DIST"), "/uwuwu_ui_bg.wasm"));

fn serve(bytes: &'static [u8], content_type: &'static str) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, content_type.parse().expect("mime"));
    // no-cache: новый деплой обязан подхватываться без сброса кэша браузера.
    headers.insert(header::CACHE_CONTROL, "no-cache".parse().expect("cc"));
    (StatusCode::OK, headers, Body::from(bytes)).into_response()
}

async fn index(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // Без куки гейта при настроенном гейте — на форму логина (#2366);
    // ассеты и API гейтятся как раньше, статика сама секретов не несёт.
    if state.gate_cookie.is_some() && !gate_ok(&state, &headers) {
        let mut h = HeaderMap::new();
        h.insert(header::LOCATION, "/login".parse().unwrap());
        return (StatusCode::FOUND, h, "").into_response();
    }
    serve(INDEX, "text/html; charset=utf-8")
}

async fn js() -> Response {
    serve(JS, "text/javascript; charset=utf-8")
}

async fn wasm() -> Response {
    serve(WASM, "application/wasm")
}

pub fn router(_state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/uwuwu_ui.js", get(js))
        .route("/uwuwu_ui_bg.wasm", get(wasm))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn app() -> Router {
        let state = Arc::new(AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: None,
            login_password: None,
            ui: None,
        });
        router(state.clone()).with_state(state)
    }

    #[tokio::test]
    async fn root_serves_html_and_assets_with_mime() {
        for (uri, mime) in [
            ("/", "text/html"),
            ("/index.html", "text/html"),
            ("/uwuwu_ui.js", "text/javascript"),
            ("/uwuwu_ui_bg.wasm", "application/wasm"),
        ] {
            let res = app()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{uri}");
            let ct = res
                .headers()
                .get(header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            assert!(ct.starts_with(mime), "{uri}: {ct}");
            let body = res.into_body().collect().await.unwrap().to_bytes();
            assert!(!body.is_empty(), "{uri}: пустое тело");
            if uri == "/" {
                let text = String::from_utf8_lossy(&body);
                assert!(
                    text.contains("uwuwu-canvas") || text.contains("UI не собран"),
                    "корень — ни наш UI, ни placeholder"
                );
            }
        }
    }

    #[tokio::test]
    async fn full_router_keeps_health_and_gated_api() {
        let state = Arc::new(AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: None,
            login_password: None,
            ui: None,
        });
        let full = crate::api::http_router(state);
        for (uri, want) in [("/", StatusCode::OK), ("/health", StatusCode::OK)] {
            let res = full
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), want, "{uri}");
        }
        let res = full
            .oneshot(
                Request::builder()
                    .uri("/api/projects")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn root_without_gate_cookie_redirects_to_login() {
        let state = Arc::new(AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: Some(Arc::new("oc_gate=xyz".into())),
            login_password: None,
            ui: None,
        });
        let full = crate::api::http_router(state);
        let res = full
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FOUND);
        assert_eq!(res.headers().get(header::LOCATION).unwrap(), "/login");
        let res = full
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("cookie", "oc_gate=xyz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn unknown_asset_is_404() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/nope.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}

//! Тесты формы логина (#2366): форма, неверный и верный пароль, 503.

use super::login::router;
use crate::api::http::AppState;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;

fn app(password: Option<&str>) -> Router {
    let state = Arc::new(AppState {
        mode: "test",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: password.map(|p| Arc::new(p.into())),
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
            10,
            15 * 60_000,
            Arc::new(crate::api::oauth::support::FakeClock::new(0))
                as Arc<dyn uwuwu_usecase::Clock>,
        )),
        ui: None,
    });
    router(state.clone()).with_state(state)
}

async fn body_text(res: axum::http::Response<Body>) -> String {
    String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned()
}

#[tokio::test]
async fn form_and_wrong_and_right_password() {
    let res = app(Some("секрет"))
        .oneshot(
            Request::builder()
                .uri("/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(body_text(res).await.contains("name=\"password\""));

    let res = app(Some("секрет"))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("password=wrong&next=/"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app(Some("секрет"))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(
                    "password=%D1%81%D0%B5%D0%BA%D1%80%D0%B5%D1%82&next=/",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(set_cookie.starts_with("oc_gate="), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
}

#[tokio::test]
async fn unconfigured_login_is_503() {
    let res = app(None)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .body(Body::from("password=x"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
}

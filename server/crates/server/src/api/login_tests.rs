//! Тесты формы логина (#2366): форма, неверный и верный пароль, 503.

use super::login::router;
use crate::api::http::AppState;
use crate::api::oauth::support::FakeClock;
use crate::api::oauth::IpLimiter;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;

fn app(password: Option<&str>) -> Router {
    app_with_limiter(password, 10, 15 * 60_000, Arc::new(FakeClock::new(0)))
}

fn app_with_limiter(
    password: Option<&str>,
    limit: u32,
    window_ms: u64,
    clock: Arc<FakeClock>,
) -> Router {
    let state = Arc::new(AppState {
        mode: "test",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: password.map(|p| Arc::new(p.into())),
        web_login_limiter: Arc::new(IpLimiter::new(
            limit,
            window_ms,
            clock as Arc<dyn uwuwu_usecase::Clock>,
        )),
        ui: None,
        attachments: None,
        oauth: None,
        analys_queue: None,
    });
    router(state.clone()).with_state(state)
}

async fn post_password(app: &Router, field: &str, ip: &str) -> axum::http::Response<Body> {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/x-www-form-urlencoded")
                .header("x-real-ip", ip)
                .body(Body::from(format!("password={field}&next=/")))
                .unwrap(),
        )
        .await
        .unwrap()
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
    // #2416: отдельного HTML-документа логина больше нет — GET /login
    // редиректит на `/` (шелл покажет экран входа или приложение).
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers().get(header::LOCATION).unwrap(), "/");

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

/// #2383: попытки 1..=L доходят до сверки (401), дальше — 429 без
/// сверки: верный пароль внутри закрытого окна тоже получает 429.
#[tokio::test]
async fn limit_threshold_answers_429_even_for_correct_password() {
    let app = app_with_limiter(Some("sekret"), 2, 15 * 60_000, Arc::new(FakeClock::new(0)));
    let res = post_password(&app, "wrong", "1.2.3.4").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = post_password(&app, "wrong", "1.2.3.4").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = post_password(&app, "wrong", "1.2.3.4").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        res.headers()
            .get(header::RETRY_AFTER)
            .unwrap()
            .to_str()
            .unwrap(),
        "900",
        "Retry-After — остаток окна в секундах"
    );
    assert_eq!(body_text(res).await, "rate limited");
    let res = post_password(&app, "sekret", "1.2.3.4").await;
    assert_eq!(
        res.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "верный пароль окно не пробивает без сверки"
    );
}

/// #2383: успешный вход сбрасывает счётчик IP — после него окно
/// неудач начинается заново (без сброса третья попытка была бы 429).
#[tokio::test]
async fn success_resets_failure_counter() {
    let app = app_with_limiter(Some("sekret"), 2, 15 * 60_000, Arc::new(FakeClock::new(0)));
    assert_eq!(
        post_password(&app, "wrong", "1.2.3.4").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_password(&app, "sekret", "1.2.3.4").await.status(),
        StatusCode::SEE_OTHER
    );
    for _ in 0..2 {
        assert_eq!(
            post_password(&app, "wrong", "1.2.3.4").await.status(),
            StatusCode::UNAUTHORIZED,
            "счётчик после успеха растёт заново"
        );
    }
    assert_eq!(
        post_password(&app, "wrong", "1.2.3.4").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// #2383: лимит per-IP — чужой адрес со своим окном не заблокирован
/// закрытым окном соседа.
#[tokio::test]
async fn limit_is_per_ip() {
    let app = app_with_limiter(Some("sekret"), 1, 15 * 60_000, Arc::new(FakeClock::new(0)));
    assert_eq!(
        post_password(&app, "wrong", "1.1.1.1").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_password(&app, "wrong", "1.1.1.1").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        post_password(&app, "wrong", "2.2.2.2").await.status(),
        StatusCode::UNAUTHORIZED,
        "другой IP — своё окно"
    );
}

/// #2383: после конца окна попытки снова доходят до сверки —
/// верный пароль проходит после паузы.
#[tokio::test]
async fn window_expiry_reopens_login() {
    let clock = Arc::new(FakeClock::new(0));
    let app = app_with_limiter(Some("sekret"), 1, 15 * 60_000, clock.clone());
    assert_eq!(
        post_password(&app, "wrong", "1.2.3.4").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_password(&app, "sekret", "1.2.3.4").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    clock.advance_ms(16 * 60_000);
    assert_eq!(
        post_password(&app, "sekret", "1.2.3.4").await.status(),
        StatusCode::SEE_OTHER,
        "окно истекло — сверка снова работает"
    );
}

async fn post_json(app: &Router, body: &str, ip: &str) -> axum::http::Response<Body> {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .header("x-real-ip", ip)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

/// #2416, таблица JSON-контракта: успех с кукой и next, 401 на
/// неверном/пустом пароле без куки, 400 на битом JSON и
/// нестроковом/отсутствующем password, sanitize next.
#[tokio::test]
async fn json_login_contract() {
    let res = post_json(&app(Some("sekret")), r#"{"password":"sekret"}"#, "1.2.3.4").await;
    assert_eq!(res.status(), StatusCode::OK);
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.starts_with("oc_gate="), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    let text = body_text(res).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["next"], "/", "next по умолчанию — корень: {text}");

    let res = post_json(
        &app(Some("sekret")),
        r#"{"password":"sekret","next":"/board"}"#,
        "1.2.3.4",
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let text = body_text(res).await;
    assert!(
        text.contains("\"next\":\"/board\""),
        "допустимый next сохранён: {text}"
    );

    let res = post_json(
        &app(Some("sekret")),
        r#"{"password":"sekret","next":"//evil.example"}"#,
        "1.2.3.4",
    )
    .await;
    let text = body_text(res).await;
    assert!(
        text.contains("\"next\":\"/\""),
        "внешний next срезан до корня: {text}"
    );

    for body in [r#"{"password":"wrong"}"#, r#"{"password":""}"#] {
        let res = post_json(&app(Some("sekret")), body, "1.2.3.4").await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{body}");
        assert!(res.headers().get(header::SET_COOKIE).is_none(), "{body}");
        let text = body_text(res).await;
        assert!(
            text.contains("Неверный логин или пароль"),
            "401 текстом ошибки (#2531 S5): {text}"
        );
        assert!(
            text.contains("attempts_left"),
            "401 несёт остаток попыток (#2531 S5): {text}"
        );
    }

    for body in ["{not json", r#"{"next":"/"}"#, r#"{"password":123}"#] {
        let res = post_json(&app(Some("sekret")), body, "1.2.3.4").await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{body}");
        let text = body_text(res).await;
        assert!(text.contains("bad request"), "400: {text}");
    }
}

/// #2416 + #2383: JSON-ветка и форма делят один инстанс лимитера —
/// исчерпание окна формой блокирует JSON и наоборот (429 + Retry-After).
#[tokio::test]
async fn json_login_shares_limiter_with_form() {
    let app = app_with_limiter(Some("sekret"), 1, 15 * 60_000, Arc::new(FakeClock::new(0)));
    assert_eq!(
        post_password(&app, "wrong", "9.9.9.9").await.status(),
        StatusCode::UNAUTHORIZED
    );
    let res = post_json(&app, r#"{"password":"sekret"}"#, "9.9.9.9").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        res.headers()
            .get(header::RETRY_AFTER)
            .unwrap()
            .to_str()
            .unwrap(),
        "900"
    );
    let text = body_text(res).await;
    assert!(text.contains("rate limited"), "429 JSON-телом: {text}");
    // JSON-попытка с другого IP доходит до сверки и сбрасывает окно.
    let res = post_json(&app, r#"{"password":"sekret"}"#, "8.8.8.8").await;
    assert_eq!(res.status(), StatusCode::OK);
}

/// #2531 S5: 401 несёт attempts_left из окна IpLimiter — убывает с
/// каждой неудачей, успешный вход сбрасывает окно (снова полный
/// лимит), а тело 429 дублирует Retry-After полем retry_after.
#[tokio::test]
async fn attempts_left_decrements_and_resets_on_success() {
    let app = app_with_limiter(Some("sekret"), 3, 15 * 60_000, Arc::new(FakeClock::new(0)));
    async fn left(app: &Router, body: &str) -> serde_json::Value {
        let res = post_json(app, body, "5.5.5.5").await;
        let text = body_text(res).await;
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("JSON-тело: {text}"))
    }
    let v = left(&app, r#"{"password":"wrong"}"#).await;
    assert_eq!(v["error"], "Неверный логин или пароль", "{v}");
    assert_eq!(v["attempts_left"], 2, "первая неудача: {v}");
    let v = left(&app, r#"{"password":"wrong"}"#).await;
    assert_eq!(v["attempts_left"], 1, "вторая неудача: {v}");
    let res = post_json(&app, r#"{"password":"sekret"}"#, "5.5.5.5").await;
    assert_eq!(res.status(), StatusCode::OK, "успех сбрасывает окно");
    let v = left(&app, r#"{"password":"wrong"}"#).await;
    assert_eq!(v["attempts_left"], 2, "после сброса снова 2: {v}");
    // Исчерпание окна: дальше 429 телом с retry_after.
    let _ = left(&app, r#"{"password":"wrong"}"#).await;
    let _ = left(&app, r#"{"password":"wrong"}"#).await;
    let res = post_json(&app, r#"{"password":"wrong"}"#, "5.5.5.5").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    let text = body_text(res).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["error"], "rate limited", "{v}");
    assert!(
        v["retry_after"].as_u64().unwrap_or(0) > 0,
        "retry_after: {v}"
    );
}

/// #2416: JSON-логин без настройки на сервере — честный 503.
#[tokio::test]
async fn json_login_unconfigured_is_503() {
    let res = post_json(&app(None), r#"{"password":"x"}"#, "1.2.3.4").await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    let text = body_text(res).await;
    assert!(text.contains("не настроен"), "{text}");
}

/// #2416: POST /logout сбрасывает куку гейта (Max-Age=0, те же атрибуты).
#[tokio::test]
async fn logout_clears_gate_cookie() {
    let res = app(Some("sekret"))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/logout")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(set_cookie.starts_with("oc_gate=;"), "{set_cookie}");
    assert!(set_cookie.contains("Max-Age=0"), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/"), "{set_cookie}");
    let text = body_text(res).await;
    assert!(text.contains("\"ok\":true"), "{text}");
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

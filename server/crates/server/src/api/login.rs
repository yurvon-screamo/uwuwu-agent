//! Форма логина веб-UI (#2366): пароль из env UWUWU_OPENCODE_PASSWORD
//! ставится кукой гейта oc_gate (значение — AppState.gate_cookie),
//! дальше браузер шлёт её same-origin fetch как раньше. Без пароля
//! или гейта на сервере — честный 503, вход никак не выдать.

use super::http::{gate_ok, AppState};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::sync::Arc;
use subtle::ConstantTimeEq;

fn sanitize_next(raw: &str) -> String {
    if raw.starts_with('/') && !raw.starts_with("//") {
        raw.to_string()
    } else {
        "/".into()
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

fn form_page(next: &str, error: bool) -> String {
    let err = if error {
        "<p style=\"color:#f87171\">Неверный пароль</p>"
    } else {
        ""
    };
    format!(
        "<!doctype html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>uwuwu — вход</title></head>\
         <body style=\"margin:0;min-height:100vh;display:flex;align-items:center;\
         justify-content:center;background:#0b0d0e;color:#edf0f3;\
         font-family:system-ui,sans-serif\">\
         <form method=\"post\" action=\"/login\" \
         style=\"width:300px;border:1px solid #262b30;padding:24px\">\
         <h1 style=\"font-size:18px;margin:0 0 16px;color:#8fd1b5\">uwuwu</h1>{err}\
         <input type=\"hidden\" name=\"next\" value=\"{}\">\
         <input type=\"password\" name=\"password\" required autofocus \
         placeholder=\"Пароль\" autocomplete=\"current-password\" \
         style=\"width:100%;box-sizing:border-box;padding:8px;margin-bottom:12px;\
         background:#111416;color:#edf0f3;border:1px solid #262b30\">\
         <button type=\"submit\" style=\"width:100%;padding:8px;\
         background:#8fd1b5;color:#082419;border:0;font-weight:600\">Войти</button>\
         </form></body></html>",
        esc(next)
    )
}

fn page(status: StatusCode, html: String) -> Response {
    let mut h = HeaderMap::new();
    h.insert(
        header::CONTENT_TYPE,
        "text/html; charset=utf-8".parse().unwrap(),
    );
    h.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    (status, h, html).into_response()
}

fn redirect(location: &str) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, location.parse().unwrap());
    (StatusCode::SEE_OTHER, h, "").into_response()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_form(body: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(body);
    let mut password = String::new();
    let mut next = "/".to_string();
    for pair in text.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "password" => password = pct_decode(v),
                "next" => next = pct_decode(v),
                _ => {}
            }
        }
    }
    (password, sanitize_next(&next))
}

async fn login_page(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if gate_ok(&state, &headers) {
        return redirect("/");
    }
    page(StatusCode::OK, form_page("/", false))
}

async fn login_submit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
) -> Response {
    let (Some(expected), Some(cookie)) = (&state.login_password, &state.gate_cookie) else {
        return page(
            StatusCode::SERVICE_UNAVAILABLE,
            "<!doctype html><title>uwuwu</title><p>Логин на этом сервере не настроен.</p>".into(),
        );
    };
    // Лимит попыток (#2383) считается до сверки пароля: попытка сверх
    // окна на IP — 429 даже с верным паролем, успех сбрасывает счётчик.
    let ip = super::oauth::routes::helpers::client_ip(&headers, &extensions);
    if let Err(retry) = state.web_login_limiter.check(&ip) {
        tracing::warn!(event = "webui.login_limited", ip = %ip, "лимит попыток веб-логина");
        let mut h = HeaderMap::new();
        h.insert(header::RETRY_AFTER, retry.to_string().parse().unwrap());
        return (StatusCode::TOO_MANY_REQUESTS, h, "rate limited").into_response();
    }
    let (password, next) = parse_form(&body);
    let ok = password.len() == expected.len()
        && bool::from(password.as_bytes().ct_eq(expected.as_bytes()));
    if !ok {
        return page(StatusCode::UNAUTHORIZED, form_page(&next, true));
    }
    state.web_login_limiter.reset(&ip);
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, next.parse().unwrap());
    let value = format!(
        "{}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=2592000",
        cookie.as_str()
    );
    h.insert(header::SET_COOKIE, value.parse().unwrap());
    (StatusCode::SEE_OTHER, h, "").into_response()
}

pub fn router(_state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new().route("/login", get(login_page).post(login_submit))
}

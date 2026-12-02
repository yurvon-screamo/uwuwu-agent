//! Вход владельца (#1814): форма логина по паролю из env.

use super::super::pages::{login_page, parse_form, valid_return_to};
use super::helpers::{client_ip, cookie, set_cookie};
use super::{NONCE_COOKIE, SESSION_COOKIE};
use axum::http::StatusCode;
use std::sync::Arc;

pub async fn login_form(
    axum::extract::State(state): axum::extract::State<Arc<super::HostState>>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    // Лимитер — слоем на роутере (middleware): здесь только форма.
    let next = parse_form(uri.query().unwrap_or(""))
        .remove("next")
        .filter(|n| valid_return_to(n))
        .unwrap_or_else(|| "/".to_string());
    if cookie(&headers, SESSION_COOKIE)
        .and_then(|sid| {
            state.sessions.with_map(|map| {
                map.get_mut(&sid).map(|row| {
                    row.active_ms = state.clock.now_ms();
                })
            })
        })
        .is_some()
    {
        return super::consent::redirect(&next);
    }
    let nonce = state.sessions.issue_nonce(state.clock.now_ms());
    login_page_response(StatusCode::OK, &nonce, &next)
}

/// Страница логина в обоих исходах: форма с новым nonce и запрет
/// кэширования/фреймов — одинаковый конверт для 200 и 401.
fn login_page_response(status: StatusCode, nonce: &str, next: &str) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        status,
        [
            (
                axum::http::header::SET_COOKIE,
                set_cookie(NONCE_COOKIE, nonce, Some(600)),
            ),
            (
                axum::http::header::CONTENT_TYPE,
                "text/html; charset=utf-8".to_string(),
            ),
            (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
            (axum::http::header::X_FRAME_OPTIONS, "DENY".to_string()),
        ],
        login_page(next, nonce),
    )
        .into_response()
}

pub async fn login_submit(
    axum::extract::State(state): axum::extract::State<Arc<super::HostState>>,
    headers: axum::http::HeaderMap,
    extensions: axum::http::Extensions,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let form = parse_form(&String::from_utf8_lossy(&body));
    let ip = client_ip(&headers, &extensions);
    if let Err(retry) = state.login_limiter.check(&ip) {
        tracing::warn!(event = "oauth.login_limited", ip = %ip, "лимит логина");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, retry.to_string())],
            "rate limited",
        )
            .into_response();
    }
    let next = form
        .get("next")
        .cloned()
        .filter(|n| valid_return_to(n))
        .unwrap_or_else(|| "/".to_string());
    let nonce_ok = form
        .get("nonce")
        .is_some_and(|n| state.sessions.take_nonce(n, state.clock.now_ms()));
    let password_ok = form.get("password").is_some_and(|p| {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(p.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        use subtle::ConstantTimeEq;
        digest.ct_eq(&state.password_hash).into()
    });
    if !(nonce_ok && password_ok) {
        tracing::warn!(event = "oauth.login_failed", ip = %ip, "неверный пароль/nonce");
        let nonce = state.sessions.issue_nonce(state.clock.now_ms());
        return login_page_response(StatusCode::UNAUTHORIZED, &nonce, &next);
    }
    let sid = uuid::Uuid::new_v4().to_string();
    let now = state.clock.now_ms();
    state.sessions.with_map(|map| {
        map.insert(
            sid.clone(),
            super::super::sessions::SessionRow {
                csrf: None,
                approvals: Vec::new(),
                active_ms: now,
                created_ms: now,
            },
        );
    });
    (
        StatusCode::SEE_OTHER,
        [
            (axum::http::header::LOCATION, next),
            (
                axum::http::header::SET_COOKIE,
                set_cookie(SESSION_COOKIE, &sid, None),
            ),
        ],
        "",
    )
        .into_response()
}

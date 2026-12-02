//! HTTP-поверхность OAuth (#1814): явные axum-роуты поверх
//! `AuthorizationService::handle`. Адаптер монтируется НЕ целиком:
//! хостовые пути (метаданные, 404-заглушки, логин) имеют приоритет.

mod consent;
pub(crate) use consent::approval_decision;
pub(crate) mod helpers;
mod login;
mod metadata;

use super::HostState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use helpers::{client_ip, cookie, percent_encode};
use std::sync::Arc;

pub const SESSION_COOKIE: &str = "uwuwu_oauth_session";
pub const NONCE_COOKIE: &str = "uwuwu_oauth_nonce";

pub fn oauth_router(state: Arc<HostState>) -> axum::Router {
    let register_limit = axum::middleware::from_fn_with_state(state.clone(), register_limiter);
    let oauth_limit = axum::middleware::from_fn_with_state(state.clone(), oauth_limiter);
    let purge = axum::middleware::from_fn_with_state(state.clone(), purge_stale);
    axum::Router::new()
        .route("/.well-known/oauth-protected-resource", get(metadata::prm))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(metadata::prm),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(metadata::as_metadata),
        )
        .route(
            "/register",
            post(forward_register).route_layer(register_limit),
        )
        .route("/authorize", get(authorize).post(authorize))
        .route("/token", post(forward_token_plane))
        .route("/revoke", post(forward_token_plane))
        .route(
            "/oauth/login",
            get(login::login_form).post(login::login_submit),
        )
        .route("/oauth/consent", post(consent::consent_submit))
        .route("/device_authorization", post(gone).get(gone))
        .route("/device", get(gone).post(gone))
        .route("/introspect", post(gone).get(gone))
        .layer(oauth_limit)
        .layer(purge)
        .with_state(state)
}

/// Эвикция на каждом запросе: сессии/TTL, nonce, окна лимитеров.
async fn purge_stale(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
    next: Next,
) -> Response {
    state.sessions.purge(state.clock.now_ms());
    next.run(req).await
}

/// Лимитер всего OAuth-роутера (метаданные, /token, /authorize,
/// /register, страницы): закрывает неаутентифицированный рост
/// nonce-карты. Порог щедрый: легитимных юзеров двое.
async fn oauth_limiter(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
    next: Next,
) -> Response {
    let ip = client_ip(req.headers(), req.extensions());
    if let Err(retry) = state.oauth_limiter.check(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, retry.to_string())],
            "rate limited",
        )
            .into_response();
    }
    next.run(req).await
}

async fn register_limiter(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
    next: Next,
) -> Response {
    let ip = client_ip(req.headers(), req.extensions());
    if let Err(retry) = state.register_limiter.check(&ip) {
        tracing::warn!(event = "oauth.register_limited", ip = %ip, "лимит DCR");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, retry.to_string())],
            "rate limited",
        )
            .into_response();
    }
    next.run(req).await
}

async fn forward_register(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
) -> Response {
    forward(&state, req).await
}

async fn forward_token_plane(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
) -> Response {
    forward(&state, req).await
}

/// Погашенные пути: 404, а не «маршрут, которого нет».
async fn gone() -> Response {
    (StatusCode::NOT_FOUND, "not served").into_response()
}

/// Анонимный посетитель — на логин, а не в 403 адаптера.
async fn authorize(
    State(state): State<Arc<HostState>>,
    req: axum::http::Request<axum::body::Body>,
) -> Response {
    let logged_in = cookie(req.headers(), SESSION_COOKIE)
        .and_then(|sid| {
            state.sessions.with_map(|map| {
                map.get_mut(&sid).map(|row| {
                    row.active_ms = state.clock.now_ms();
                })
            })
        })
        .is_some();
    if !logged_in {
        let path = req
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/authorize");
        let next = percent_encode(path);
        return (
            StatusCode::SEE_OTHER,
            [(
                axum::http::header::LOCATION,
                format!("/oauth/login?next={next}"),
            )],
            "",
        )
            .into_response();
    }
    forward(&state, req).await
}

/// Пересылка запроса в адаптер без изменения (query, тело, заголовки).
async fn forward(state: &HostState, req: axum::http::Request<axum::body::Body>) -> Response {
    let resp = state.service.handle(req).await;
    let (parts, body) = resp.into_parts();
    Response::from_parts(parts, axum::body::Body::from(body.into_bytes()))
}

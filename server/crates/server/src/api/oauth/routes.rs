//! HTTP-поверхность OAuth (#1814): явные axum-роуты поверх
//! `AuthorizationService::handle`. Адаптер монтируется НЕ целиком:
//! хостовые пути (метаданные, 404-заглушки, логин) имеют приоритет.

use super::pages::{approval_key, consent_page, login_page, parse_form, valid_return_to};
use super::HostState;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oauth_as::{ApprovalDecision, ApprovalRequest};
use std::net::SocketAddr;
use std::sync::Arc;

pub const SESSION_COOKIE: &str = "uwuwu_oauth_session";
const NONCE_COOKIE: &str = "uwuwu_oauth_nonce";
const NONCE_TTL_MS: u64 = 10 * 60 * 1000;

/// Cookie из заголовка: первое точное совпадение имени.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(axum::http::header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| {
            let (k, v) = part.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
        .next()
}

/// IP клиента: Railway перезаписывает `X-Real-IP` на edge, спуфинг
/// невозможен; fallback — peer соединения, последний шанс — общий
/// бакет стенда (последовательные пробы, не прод).
fn client_ip(headers: &HeaderMap, extensions: &axum::http::Extensions) -> String {
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
    {
        return ip.to_string();
    }
    if let Some(addr) = extensions.get::<ConnectInfo<SocketAddr>>() {
        return addr.0.ip().to_string();
    }
    "direct".to_string()
}

/// Решение согласия: one-shot ключ (клиент + точный скоуп) съедается
/// здесь; иначе — страница согласия хоста (не адаптера).
pub fn approval_decision(
    sessions: &super::Sessions,
    default_scope: &str,
    req: &ApprovalRequest<'_>,
) -> ApprovalDecision {
    let key = approval_key(req.client_id.as_str(), &req.scope.to_string());
    let sid = match cookie(req.headers, SESSION_COOKIE) {
        Some(sid) => sid,
        None => return ApprovalDecision::Deny,
    };
    let mut map = sessions.map.lock().expect("oauth session lock");
    let Some(row) = map.get_mut(&sid) else {
        return ApprovalDecision::Deny;
    };
    if let Some(pos) = row.approvals.iter().position(|(k, _)| *k == key) {
        let (_, allow) = row.approvals.swap_remove(pos);
        return if allow {
            ApprovalDecision::Approve
        } else {
            ApprovalDecision::Deny
        };
    }
    let host = redirect_host(req.redirect_uri);
    let _ = default_scope;
    let page = consent_page(
        req.client_id.as_str(),
        &req.scope.to_string(),
        &host,
        &req.uri.to_string(),
        &issue_csrf(&mut row.csrf),
    );
    ApprovalDecision::Respond(Box::new(html_response(StatusCode::OK, page)))
}

fn redirect_host(redirect_uri: &str) -> String {
    let rest = redirect_uri
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(redirect_uri);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn issue_csrf(slot: &mut Option<String>) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    *slot = Some(token.clone());
    token
}

fn html_response(status: StatusCode, page: String) -> oauth_as::http::Response {
    let mut resp = oauth_as::http::Response::new(oauth_as::http::Body::from(
        oauth_as::http::Bytes::from(page),
    ));
    *resp.status_mut() =
        axum::http::StatusCode::from_u16(status.as_u16()).expect("oauth html status");
    resp.headers_mut().insert(
        "content-type",
        "text/html; charset=utf-8"
            .parse()
            .expect("oauth html ctype"),
    );
    resp
}

fn set_cookie(name: &str, value: &str, max_age: Option<u64>) -> String {
    let mut cookie = format!("{name}={value}; HttpOnly; Secure; SameSite=Lax; Path=/");
    if let Some(secs) = max_age {
        cookie.push_str(&format!("; Max-Age={secs}"));
    }
    cookie
}

/// Пересылка запроса в адаптер без изменения (query, тело, заголовки).
async fn forward(state: &HostState, req: axum::http::Request<axum::body::Body>) -> Response {
    let resp = state.service.handle(req).await;
    let (parts, body) = resp.into_parts();
    Response::from_parts(parts, axum::body::Body::from(body.into_bytes()))
}

pub fn oauth_router(state: Arc<HostState>) -> axum::Router {
    let register_limit = axum::middleware::from_fn_with_state(state.clone(), register_limiter);
    axum::Router::new()
        .route("/.well-known/oauth-protected-resource", get(prm))
        .route("/.well-known/oauth-protected-resource/mcp", get(prm))
        .route("/.well-known/oauth-authorization-server", get(as_metadata))
        .route(
            "/register",
            post(forward_register).route_layer(register_limit),
        )
        .route("/authorize", get(authorize).post(authorize))
        .route("/token", post(forward_token))
        .route("/revoke", post(forward_token))
        .route("/oauth/login", get(login_form).post(login_submit))
        .route("/oauth/consent", post(consent_submit))
        .route("/device_authorization", post(gone))
        .route("/device", get(gone).post(gone))
        .route("/introspect", post(gone))
        .with_state(state)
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

async fn forward_token(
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
            state
                .sessions
                .map
                .lock()
                .expect("oauth session lock")
                .get(&sid)
                .map(|_| ())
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

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// PRM (RFC 9728): ресурс + его AS. Корень и суффикс — один документ.
async fn prm(State(state): State<Arc<HostState>>) -> Response {
    let doc = oauth_as::resource_metadata::ProtectedResourceConfig::new(
        state.resource.clone(),
        state.issuer.clone(),
    );
    let mut full = doc;
    full.scopes_supported = Some(vec![crate::config::OAUTH_SCOPE_MCP.to_string()]);
    let meta = oauth_as::resource_metadata::ProtectedResourceMetadata::from_config(&full);
    axum::Json(meta).into_response()
}

/// AS-метаданные хоста: `server.metadata()` минус погашенное — поле
/// девайс-эндпоинта и оба лишних гранта. Реклама = обслуживание.
async fn as_metadata(State(state): State<Arc<HostState>>) -> Response {
    let meta = state.server.metadata();
    let mut value = serde_json::to_value(&meta).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("device_authorization_endpoint");
        if let Some(grants) = obj
            .get_mut("grant_types_supported")
            .and_then(|g| g.as_array_mut())
        {
            grants.retain(|g| {
                g.as_str()
                    .is_some_and(|s| s == "authorization_code" || s == "refresh_token")
            });
        }
    }
    axum::Json(value).into_response()
}

async fn login_form(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let next = query_param(uri.query().unwrap_or(""), "next").unwrap_or_else(|| "/".to_string());
    if cookie(&headers, SESSION_COOKIE).is_some() {
        return redirect(&next);
    }
    let nonce = uuid::Uuid::new_v4().to_string();
    state
        .sessions
        .nonces
        .lock()
        .expect("oauth nonce lock")
        .insert(
            nonce.clone(),
            state.clock.now_ms().saturating_add(NONCE_TTL_MS),
        );
    (
        StatusCode::OK,
        [
            (
                axum::http::header::SET_COOKIE,
                set_cookie(NONCE_COOKIE, &nonce, Some(600)),
            ),
            (
                axum::http::header::CONTENT_TYPE,
                "text/html; charset=utf-8".to_string(),
            ),
        ],
        login_page(&next, &nonce),
    )
        .into_response()
}

async fn login_submit(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    body: axum::body::Bytes,
) -> Response {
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
    let nonce_ok = form
        .get("nonce")
        .and_then(|n| {
            state
                .sessions
                .nonces
                .lock()
                .expect("oauth nonce lock")
                .remove(n)
                .filter(|exp| *exp >= state.clock.now_ms())
        })
        .is_some();
    let next = form.get("next").cloned().unwrap_or_else(|| "/".to_string());
    let next = if valid_return_to(&next) {
        next
    } else {
        "/".to_string()
    };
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
        return (
            StatusCode::UNAUTHORIZED,
            [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
            "<p>Login failed.</p>",
        )
            .into_response();
    }
    let sid = uuid::Uuid::new_v4().to_string();
    state
        .sessions
        .map
        .lock()
        .expect("oauth session lock")
        .insert(
            sid.clone(),
            super::SessionRow {
                csrf: None,
                approvals: Vec::new(),
            },
        );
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

async fn consent_submit(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let form = parse_form(&String::from_utf8_lossy(&body));
    let sid = match cookie(&headers, SESSION_COOKIE) {
        Some(sid) => sid,
        None => return redirect("/oauth/login"),
    };
    let return_to = form.get("return_to").cloned().unwrap_or_default();
    if !valid_return_to(&return_to) {
        return (StatusCode::BAD_REQUEST, "bad return_to").into_response();
    }
    let mut map = state.sessions.map.lock().expect("oauth session lock");
    let Some(row) = map.get_mut(&sid) else {
        return redirect("/oauth/login");
    };
    let presented = form.get("csrf_token").cloned().unwrap_or_default();
    let expected = row.csrf.take().unwrap_or_default();
    if expected.is_empty()
        || presented.len() != expected.len()
        || !bool::from(subtle::ConstantTimeEq::ct_eq(
            presented.as_bytes(),
            expected.as_bytes(),
        ))
    {
        return (StatusCode::FORBIDDEN, "expired form").into_response();
    }
    let query = return_to.split_once('?').map(|(_, q)| q).unwrap_or("");
    let pairs = parse_form(query);
    let Some(client_id) = pairs.get("client_id").cloned() else {
        return (StatusCode::BAD_REQUEST, "no client_id").into_response();
    };
    let scope = pairs
        .get("scope")
        .and_then(|s| oauth_as::ScopeSet::parse(s).ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| state.default_scope.clone());
    let allow = form.get("action").map(String::as_str) == Some("allow");
    row.approvals
        .push((approval_key(&client_id, &scope), allow));
    drop(map);
    if allow {
        state
            .server
            .store()
            .mark_authorized(&oauth_as::ClientId::new(client_id));
    }
    redirect(&return_to)
}

fn redirect(to: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [(axum::http::header::LOCATION, to.to_string())],
        "",
    )
        .into_response()
}

fn query_param(query: &str, name: &str) -> Option<String> {
    parse_form(query).remove(name)
}

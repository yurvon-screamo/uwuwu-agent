//! Согласие владельца (#1814): one-shot одобрение и страница согласия.

use super::super::pages::{approval_key, consent_page, html_response, parse_form, valid_return_to};
use super::super::sessions::Sessions;
use super::helpers::cookie;
use super::SESSION_COOKIE;
use oauth_as::{ApprovalDecision, ApprovalRequest};
use std::sync::Arc;

/// Решение согласия: one-shot ключ (клиент + точный скоуп) съедается
/// здесь; иначе — страница согласия хоста (не адаптера).
pub fn approval_decision(sessions: &Sessions, req: &ApprovalRequest<'_>) -> ApprovalDecision {
    let key = approval_key(req.client_id.as_str(), &req.scope.to_string());
    let sid = match cookie(req.headers, SESSION_COOKIE) {
        Some(sid) => sid,
        None => return ApprovalDecision::Deny,
    };
    let outcome = sessions.with_map(|map| {
        let row = map.get_mut(&sid)?;
        if let Some(pos) = row.approvals.iter().position(|(k, _)| *k == key) {
            let (_, allow) = row.approvals.swap_remove(pos);
            Some(allow)
        } else {
            row.csrf = Some(issue_csrf());
            None
        }
    });
    match outcome {
        Some(true) => ApprovalDecision::Approve,
        Some(false) => ApprovalDecision::Deny,
        None => {
            let csrf = sessions.with_map(|map| {
                map.get(&sid)
                    .and_then(|row| row.csrf.clone())
                    .unwrap_or_default()
            });
            let page = consent_page(
                req.client_id.as_str(),
                &req.scope.to_string(),
                &redirect_host(req.redirect_uri),
                &req.uri.to_string(),
                &csrf,
            );
            ApprovalDecision::Respond(Box::new(html_response(axum::http::StatusCode::OK, page)))
        }
    }
}

fn redirect_host(redirect_uri: &str) -> String {
    let rest = redirect_uri
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(redirect_uri);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn issue_csrf() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn redirect(to: &str) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        axum::http::StatusCode::SEE_OTHER,
        [(axum::http::header::LOCATION, to.to_string())],
        "",
    )
        .into_response()
}

pub async fn consent_submit(
    axum::extract::State(state): axum::extract::State<Arc<super::HostState>>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let form = parse_form(&String::from_utf8_lossy(&body));
    let sid = match cookie(&headers, SESSION_COOKIE) {
        Some(sid) => sid,
        None => return redirect("/oauth/login"),
    };
    let return_to = form.get("return_to").cloned().unwrap_or_default();
    if !valid_return_to(&return_to) {
        return (axum::http::StatusCode::BAD_REQUEST, "bad return_to").into_response();
    }
    let decision = state.sessions.with_map(|map| {
        let row = map.get_mut(&sid)?;
        row.active_ms = state.clock.now_ms();
        let presented = form.get("csrf_token").cloned().unwrap_or_default();
        let expected = row.csrf.take().unwrap_or_default();
        if expected.is_empty()
            || presented.len() != expected.len()
            || !bool::from(subtle::ConstantTimeEq::ct_eq(
                presented.as_bytes(),
                expected.as_bytes(),
            ))
        {
            return Some(Err(()));
        }
        let query = return_to.split_once('?').map(|(_, q)| q).unwrap_or("");
        let pairs = parse_form(query);
        let client_id = pairs.get("client_id")?.clone();
        let scope = pairs
            .get("scope")
            .and_then(|s| oauth_as::ScopeSet::parse(s).ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| state.default_scope.clone());
        let allow = form.get("action").map(String::as_str) == Some("allow");
        row.approvals
            .push((approval_key(&client_id, &scope), allow));
        Some(Ok((client_id, allow)))
    });
    let (client_id, allow) = match decision {
        Some(Ok(v)) => v,
        Some(Err(())) => {
            return (axum::http::StatusCode::FORBIDDEN, "expired form").into_response()
        }
        None => return redirect("/oauth/login"),
    };
    if allow {
        state
            .server
            .store()
            .mark_authorized(&oauth_as::ClientId::new(client_id))
            .await;
    }
    redirect(&return_to)
}

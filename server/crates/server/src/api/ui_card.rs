//! REST-обработчики интерфейса задач (#1531 С6): карточка задачи.

use super::http::AppState;
use super::ui::{err, gate, ok, ui};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde_json::json;
use std::sync::Arc;

pub(crate) async fn task_card(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let client = match crate::db::checkout(ui.pg.pool(), "api.ui_card").await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let row = match client
        .query_opt(
            "SELECT number, project, title, status, kind, priority, complexity, depth, \
             automerge, direct, branch, pr_url, prev_status, statement, result, \
             (extract(epoch from closed_at)*1000)::bigint AS closed_ms \
             FROM tasks WHERE number = $1",
            &[&n],
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let Some(r) = row else {
        return err(StatusCode::NOT_FOUND, &format!("task #{n}"));
    };
    let comments = match client
        .query(
            "SELECT id, actor_kind, actor_ref, channel, body, reply_to, \
             (extract(epoch from created_at)*1000)::bigint AS created_ms \
             FROM task_comments WHERE number = $1 ORDER BY id",
            &[&n],
        )
        .await
    {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let sessions = match client
        .query(
            "SELECT slot, session_id, (extract(epoch from claimed_at)*1000)::bigint AS claimed_ms \
             FROM task_sessions WHERE number = $1 AND cleared_at IS NULL ORDER BY slot, id",
            &[&n],
        )
        .await
    {
        Ok(s) => s,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let attachments = match attachments_json(&client, n).await {
        Ok(a) => a,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    ok(json!({
        "number": r.get::<_, i64>("number"),
        "project": r.get::<_, String>("project"),
        "title": r.get::<_, String>("title"),
        "status": r.get::<_, String>("status"),
        "kind": r.get::<_, Option<String>>("kind"),
        "priority": r.get::<_, String>("priority"),
        "complexity": r.get::<_, String>("complexity"),
        "depth": r.get::<_, String>("depth"),
        "automerge": r.get::<_, bool>("automerge"),
        "direct": r.get::<_, bool>("direct"),
        // Единый предикат причины закрытия (#3594): считает сервер (домен),
        // UI читает флаг — второй копии в UI нет.
        "close_needs_reason": uwuwu_domain::Status::close_needs_reason(
            uwuwu_usecase::parse_status(&r.get::<_, String>("status")),
            r.get::<_, Option<String>>("pr_url")
                .is_some_and(|u| !u.trim().is_empty()),
            r.get::<_, Option<String>>("branch")
                .is_some_and(|b| !b.trim().is_empty()),
            r.get::<_, String>("result").trim().is_empty(),
            r.get::<_, bool>("direct"),
        ),
        "branch": r.get::<_, Option<String>>("branch"),
        "pr": r.get::<_, Option<String>>("pr_url"),
        "prev_status": r.get::<_, Option<String>>("prev_status"),
        "closed_ms": r.get::<_, Option<i64>>("closed_ms"),
        "statement": r.get::<_, String>("statement"),
        "result": r.get::<_, String>("result"),
        "comments": comments.iter().map(|c| json!({
            "id": c.get::<_, i64>("id"),
            "actor_kind": c.get::<_, String>("actor_kind"),
            "channel": c.get::<_, String>("channel"),
            "actor_ref": c.get::<_, Option<String>>("actor_ref"),
            "body": c.get::<_, String>("body"),
            "reply_to": c.get::<_, Option<i64>>("reply_to"),
            "created_ms": c.get::<_, i64>("created_ms"),
        })).collect::<Vec<_>>(),
        "sessions": sessions.iter().map(|s| json!({
            "slot": s.get::<_, String>("slot"),
            "session_id": s.get::<_, String>("session_id"),
            "claimed_ms": s.get::<_, i64>("claimed_ms"),
        })).collect::<Vec<_>>(),
        "attachments": attachments,
    }))
}

/// Вложения карточки (#2374): только подтверждённые, размер известен.
async fn attachments_json(
    client: &deadpool_postgres::Object,
    n: i64,
) -> Result<Vec<serde_json::Value>, String> {
    let rows = client
        .query(
            "SELECT id::text AS id, filename, content_type, size, comment_id, \
             (extract(epoch from created_at)*1000)::bigint AS created_ms \
             FROM attachments WHERE task_number = $1 AND state = 'ready' \
             ORDER BY created_at, id",
            &[&n],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|a| {
            json!({
                "id": a.get::<_, String>("id"),
                "filename": a.get::<_, String>("filename"),
                "content_type": a.get::<_, String>("content_type"),
                "size": a.get::<_, Option<i64>>("size"),
                "comment_id": a.get::<_, Option<i64>>("comment_id"),
                "created_ms": a.get::<_, i64>("created_ms"),
            })
        })
        .collect())
}

//! REST-обработчики интерфейса задач (#1531 С6), часть: цели.

use super::http::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::ui::{err, gate, ok, ui};
pub(crate) async fn list_goals(
    State(state): State<Arc<AppState>>,
    Path(p): Path<String>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let rows = client
        .query(
            "SELECT id, title, body, status FROM goals WHERE project = $1 ORDER BY id",
            &[&p],
        )
        .await;
    match rows {
        Ok(rows) => ok(json!({
            "goals": rows.iter().map(|r| json!({
                "id": r.get::<_, i64>("id"),
                "title": r.get::<_, String>("title"),
                "body": r.get::<_, String>("body"),
                "status": r.get::<_, String>("status"),
            })).collect::<Vec<_>>()
        })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct GoalBody {
    title: String,
    body: Option<String>,
    status: Option<String>,
}

pub(crate) async fn create_goal(
    State(state): State<Arc<AppState>>,
    Path(p): Path<String>,
    headers: HeaderMap,
    Json(b): Json<GoalBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let status = if b.status.as_deref() == Some("closed") {
        "closed"
    } else {
        "open"
    };
    let body = b.body.unwrap_or_default();
    let row = client
        .query_one(
            "INSERT INTO goals (id, project, title, body, status) \
             VALUES ((SELECT COALESCE(max(id), 0) + 1 FROM goals WHERE project = $1), $1, $2, $3, $4) RETURNING id",
            &[&p, &b.title, &body, &status],
        )
        .await;
    match row {
        Ok(r) => ok(json!({ "id": r.get::<_, i64>("id") })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct GoalPatch {
    title: Option<String>,
    body: Option<String>,
    status: Option<String>,
}

pub(crate) async fn edit_goal(
    State(state): State<Arc<AppState>>,
    Path((_p, id)): Path<(String, i64)>,
    headers: HeaderMap,
    Json(b): Json<GoalPatch>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    if let Some(t) = &b.title {
        let _ = client
            .execute(
                "UPDATE goals SET title = $1, updated_at = now() WHERE id = $2",
                &[t, &id],
            )
            .await;
    }
    if let Some(body) = &b.body {
        let _ = client
            .execute(
                "UPDATE goals SET body = $1, updated_at = now() WHERE id = $2",
                &[body, &id],
            )
            .await;
    }
    if let Some(s) = &b.status {
        if s == "open" || s == "closed" {
            let _ = client
                .execute(
                    "UPDATE goals SET status = $1, updated_at = now() WHERE id = $2",
                    &[s, &id],
                )
                .await;
        }
    }
    ok(json!({ "id": id }))
}

pub(crate) async fn delete_goal(
    State(state): State<Arc<AppState>>,
    Path((_p, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    match client
        .execute("DELETE FROM goals WHERE id = $1", &[&id])
        .await
    {
        Ok(_) => ok(json!({ "id": id, "deleted": true })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}


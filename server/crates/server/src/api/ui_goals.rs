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
    let client = match crate::db::checkout(ui.pg.pool(), "api.ui_goals").await {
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
    if let Some(st) = b.status.as_deref() {
        if st != "open" && st != "closed" {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("неизвестный статус цели «{st}»"),
            );
        }
    }
    let status = if b.status.as_deref() == Some("closed") {
        "closed"
    } else {
        "open"
    };
    let body = b.body.unwrap_or_default();
    match ui.pg.create_goal(&p, &b.title, &body, status).await {
        Ok(id) => ok(json!({ "id": id })),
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
    if let Some(s) = b.status.as_deref() {
        if s != "open" && s != "closed" {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("неизвестный статус цели «{s}»"),
            );
        }
    }
    match goal_project(&ui, _p.clone(), id).await {
        Ok(false) => return err(StatusCode::NOT_FOUND, &format!("goal #{id}")),
        Ok(true) => {}
        Err(resp) => return *resp,
    }
    match ui
        .pg
        .edit_goal(
            id,
            b.title.as_deref(),
            b.body.as_deref(),
            b.status.as_deref(),
        )
        .await
    {
        Ok(true) => ok(json!({ "id": id })),
        Ok(false) => err(StatusCode::NOT_FOUND, &format!("goal #{id}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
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
    match goal_project(&ui, _p.clone(), id).await {
        Ok(false) => return err(StatusCode::NOT_FOUND, &format!("goal #{id}")),
        Ok(true) => {}
        Err(resp) => return *resp,
    }
    match ui.pg.delete_goal(id).await {
        Ok(true) => ok(json!({ "id": id, "deleted": true })),
        Ok(false) => err(StatusCode::NOT_FOUND, &format!("goal #{id}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// Проект цели из пути обязан совпадать с проектом строки (404 при чужом id).
async fn goal_project(
    ui: &super::ui::UiState,
    project: String,
    id: i64,
) -> Result<bool, Box<axum::response::Response>> {
    let client = match crate::db::checkout(ui.pg.pool(), "api.ui_goals").await {
        Ok(c) => c,
        Err(e) => {
            return Err(Box::new(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            )))
        }
    };
    let row = client
        .query_opt("SELECT project FROM goals WHERE id = $1", &[&id])
        .await;
    match row {
        Ok(Some(r)) => Ok(r.get::<_, String>("project") == project),
        Ok(None) => Ok(false),
        Err(e) => Err(Box::new(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &e.to_string(),
        ))),
    }
}

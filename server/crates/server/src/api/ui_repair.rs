//! REST-обработчики интерфейса задач (#1531 С6): ремонтный набор карточки.

use super::http::AppState;
use super::ui::{err, gate, ok, project_of, sql_exec, ui};
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::Slot;
use uwuwu_usecase::{TaskBoardRepo, TaskWriter};

#[derive(Debug, Deserialize)]
pub(crate) struct ReasonBody {
    reason: Option<String>,
}

pub(crate) async fn close_task(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
    Json(b): Json<ReasonBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if let Some(reason) = b.reason.as_deref().filter(|r| !r.trim().is_empty()) {
        let _ = ui.writer.comment(n as u64, reason, None).await;
    }
    match ui.writer.close(n as u64, false).await {
        Ok(()) => ok(json!({ "number": n, "status": "Done" })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

pub(crate) async fn reopen_task(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
    Json(b): Json<ReasonBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if let Err(e) = sql_exec(
        &ui,
        &format!("UPDATE tasks SET status = 'In Progress', closed_at = NULL, prev_status = NULL, updated_at = now() WHERE number = {n}"),
    )
    .await
    {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    if let Some(reason) = b.reason.as_deref().filter(|r| !r.trim().is_empty()) {
        let _ = ui.writer.comment(n as u64, reason, None).await;
    }
    ok(json!({ "number": n, "status": "In Progress" }))
}

pub(crate) async fn delete_task(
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
    match sql_exec(
        &ui,
        &format!("UPDATE tasks SET prev_status = status, status = 'Deleted', updated_at = now() WHERE number = {n}"),
    )
    .await
    {
        Ok(()) => ok(json!({ "number": n, "status": "Deleted" })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

pub(crate) async fn restore_task(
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
    match sql_exec(
        &ui,
        &format!("UPDATE tasks SET status = COALESCE(prev_status, 'Todo'), prev_status = NULL, updated_at = now() WHERE number = {n}"),
    )
    .await
    {
        Ok(()) => ok(json!({ "number": n, "restored": true })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

pub(crate) async fn clear_session(
    State(state): State<Arc<AppState>>,
    Path((n, slot_raw)): Path<(i64, String)>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let Some(slot) = Slot::ALL
        .into_iter()
        .find(|s| uwuwu_usecase::slot_key(*s) == slot_raw)
    else {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("unknown slot «{slot_raw}»"),
        );
    };
    match ui.pg.clear_session("", n as u64, slot).await {
        Ok(()) => ok(json!({ "number": n, "slot": slot_raw, "cleared": true })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

pub(crate) async fn abort_task(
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
    let Some(project) = project_of(&ui, n).await else {
        return err(StatusCode::NOT_FOUND, &format!("task #{n}"));
    };
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let status_row = client
        .query_opt("SELECT status FROM tasks WHERE number = $1", &[&n])
        .await;
    let status = match status_row {
        Ok(Some(r)) => uwuwu_usecase::parse_status(&r.get::<_, String>("status")),
        _ => return err(StatusCode::NOT_FOUND, &format!("task #{n}")),
    };
    let Some(slot) = status.stage_slot() else {
        return err(
            StatusCode::BAD_REQUEST,
            &format!(
                "статус {} не имеет стадийного слота",
                uwuwu_usecase::status_name(status)
            ),
        );
    };
    let session_row = client
        .query_opt(
            "SELECT session_id FROM task_sessions WHERE number = $1 AND slot = $2 AND cleared_at IS NULL ORDER BY id DESC LIMIT 1",
            &[&n, &uwuwu_usecase::slot_key(slot)],
        )
        .await;
    let session_id = match session_row {
        Ok(Some(r)) => r.get::<_, String>("session_id"),
        _ => {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("слот {} пуст", uwuwu_usecase::slot_key(slot)),
            )
        }
    };
    match ui
        .sessions
        .project(&project)
        .abort_session(&session_id)
        .await
    {
        Ok(()) => ok(json!({ "number": n, "session": session_id, "aborted": true })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}


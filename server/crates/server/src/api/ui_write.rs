//! REST-обработчики интерфейса задач (#1531 С6), часть: мутации карточки.

use super::http::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_usecase::{
    TaskPatch, TaskWriter,
};

use super::ui::{err, gate, ok, project_of, sql_exec, ui};
#[derive(Debug, Deserialize)]
pub(crate) struct PatchTaskBody {
    status: Option<String>,
    title: Option<String>,
    priority: Option<String>,
    complexity: Option<String>,
    automerge: Option<bool>,
    depth: Option<String>,
    kind: Option<String>,
    branch: Option<String>,
    pr: Option<String>,
    override_status: Option<bool>,
}

pub(crate) async fn patch_task(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
    Json(b): Json<PatchTaskBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let project = match project_of(&ui, n).await {
        Some(p) => p,
        None => return err(StatusCode::NOT_FOUND, &format!("task #{n}")),
    };
    if b.override_status == Some(true) {
        if let Some(raw) = &b.status {
            let status = uwuwu_usecase::parse_status(raw);
            let name = uwuwu_usecase::status_name(status);
            if let Err(e) = sql_exec(
                &ui,
                &format!(
                    "UPDATE tasks SET status = '{name}', updated_at = now() WHERE number = {n}"
                ),
            )
            .await
            {
                return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
            }
            return ok(json!({ "number": n, "status": name }));
        }
    }
    let patch = TaskPatch {
        status: b.status.as_deref().map(uwuwu_usecase::parse_status),
        branch: b.branch,
        pr: b.pr,
        priority: b.priority,
        complexity: b.complexity,
        title: b.title,
        automerge: b.automerge,
        depth: b
            .depth
            .as_deref()
            .and_then(|d| uwuwu_usecase::parse_depth_strict(d).ok()),
        direct: None,
        kind: b.kind.as_deref().and_then(uwuwu_usecase::parse_task_type),
        owner_answer: None,
        verdict: None,
    };
    match ui.writer.edit(&project, n as u64, patch).await {
        Ok(_) => ok(json!({ "number": n, "updated": true })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommentBody {
    text: String,
    reply_to: Option<String>,
}

pub(crate) async fn post_comment(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
    Json(b): Json<CommentBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    match ui
        .writer
        .comment(n as u64, &b.text, b.reply_to.as_deref())
        .await
    {
        Ok(posted) => {
            // REST-пост — владелец: адаптер пишет 'agent', актор правим по id
            if let Some(id) = posted.database_id {
                let _ = sql_exec(
                    &ui,
                    &format!("UPDATE task_comments SET actor_kind = 'owner' WHERE id = {id}"),
                )
                .await;
            }
            ok(json!({ "id": posted.database_id, "node_id": posted.node_id }))
        }
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}


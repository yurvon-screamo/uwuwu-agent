//! REST API интерфейса задач (#1531 С6): доски, карточка, цели,
//! расписание, ремонтный набор владельца. Гейт — общий с вики-артефактом
//! (кука oc_gate или OAuth-токен после #2318; статичный bearer не принимается).
//! Записи идут юзкейсами писателя задач; ремонтные операции (override
//! статуса, soft-delete/restore, abort) — прямые SQL-операции адаптера.

use super::http::{gate_ok, AppState};
use crate::board::PostgresBoard;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_domain::{Slot, Status};
use uwuwu_usecase::{
    CronUseCase, NewTask, SessionRouter, TaskBoardRepo, TaskPatch, TaskWriteUseCase, TaskWriter,
    WikiRepo,
};

pub struct UiState {
    pub pg: Arc<PostgresBoard>,
    pub writer: Arc<TaskWriteUseCase>,
    pub sessions: Arc<SessionRouter>,
    pub wiki: Arc<dyn WikiRepo>,
    pub crons: Arc<CronUseCase>,
    /// (project, board)
    pub boards: Vec<(String, String)>,
}

pub fn router(_state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/projects", get(list_projects))
        .route("/api/projects/{p}/board", get(board_view))
        .route("/api/projects/{p}/tasks", post(create_task))
        .route(
            "/api/tasks/{n}",
            get(task_card).patch(patch_task).delete(delete_task),
        )
        .route("/api/tasks/{n}/comments", post(post_comment))
        .route("/api/tasks/{n}/close", post(close_task))
        .route("/api/tasks/{n}/reopen", post(reopen_task))
        .route("/api/tasks/{n}/restore", post(restore_task))
        .route("/api/tasks/{n}/abort", post(abort_task))
        .route("/api/tasks/{n}/sessions/{slot}/clear", post(clear_session))
        .route("/api/projects/{p}/goals", get(list_goals).post(create_goal))
        .route(
            "/api/projects/{p}/goals/{id}",
            patch(edit_goal).delete(delete_goal),
        )
        .route("/api/crons", get(list_crons).post(create_cron))
        .route("/api/crons/{name}", patch(edit_cron).delete(delete_cron))
}

fn ui(state: &AppState) -> Option<Arc<UiState>> {
    state.ui.clone()
}

fn gate(state: &AppState, headers: &HeaderMap) -> bool {
    gate_ok(state, headers)
}

fn err(status: StatusCode, msg: &str) -> axum::response::Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn ok(v: Value) -> axum::response::Response {
    (StatusCode::OK, Json(v)).into_response()
}

#[derive(Debug, Deserialize)]
struct BoardQuery {
    closed: Option<String>,
}

async fn list_projects(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let projects: Vec<Value> = ui
        .boards
        .iter()
        .map(|(p, _)| json!({ "name": p }))
        .collect();
    ok(json!({ "projects": projects }))
}

async fn board_view(
    State(state): State<Arc<AppState>>,
    Path(p): Path<String>,
    Query(q): Query<BoardQuery>,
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
    let include_closed = q.closed.as_deref() == Some("1");
    let rows = client
        .query(
            "SELECT number, title, status, kind, priority, complexity, depth, \
             automerge, direct, branch, pr_url FROM tasks \
             WHERE project = $1 AND status <> 'Deleted' \
             AND ($2 OR status <> 'Done') ORDER BY number",
            &[&p, &include_closed],
        )
        .await;
    match rows {
        Ok(rows) => {
            let tasks: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "number": r.get::<_, i64>("number"),
                        "title": r.get::<_, String>("title"),
                        "status": r.get::<_, String>("status"),
                        "kind": r.get::<_, Option<String>>("kind"),
                        "priority": r.get::<_, String>("priority"),
                        "complexity": r.get::<_, String>("complexity"),
                        "depth": r.get::<_, String>("depth"),
                        "automerge": r.get::<_, bool>("automerge"),
                        "direct": r.get::<_, bool>("direct"),
                        "branch": r.get::<_, Option<String>>("branch"),
                        "pr": r.get::<_, Option<String>>("pr_url"),
                    })
                })
                .collect();
            ok(json!({ "project": p, "tasks": tasks }))
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn task_card(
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
    let client = match ui.pg.pool().get().await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let row = match client
        .query_opt(
            "SELECT number, project, title, status, kind, priority, complexity, depth, \
             automerge, direct, branch, pr_url, prev_status, body, \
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
    let comments = client
        .query(
            "SELECT id, actor_kind, actor_ref, body, reply_to, \
             (extract(epoch from created_at)*1000)::bigint AS created_ms \
             FROM task_comments WHERE number = $1 ORDER BY id",
            &[&n],
        )
        .await
        .unwrap_or_default();
    let sessions = client
        .query(
            "SELECT slot, session_id, (extract(epoch from claimed_at)*1000)::bigint AS claimed_ms \
             FROM task_sessions WHERE number = $1 AND cleared_at IS NULL ORDER BY slot, id",
            &[&n],
        )
        .await
        .unwrap_or_default();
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
        "branch": r.get::<_, Option<String>>("branch"),
        "pr": r.get::<_, Option<String>>("pr_url"),
        "prev_status": r.get::<_, Option<String>>("prev_status"),
        "closed_ms": r.get::<_, Option<i64>>("closed_ms"),
        "body": r.get::<_, String>("body"),
        "comments": comments.iter().map(|c| json!({
            "id": c.get::<_, i64>("id"),
            "actor_kind": c.get::<_, String>("actor_kind"),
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
    }))
}

#[derive(Debug, Deserialize)]
struct CreateTaskBody {
    title: String,
    body: Option<String>,
    kind: Option<String>,
    priority: Option<String>,
    complexity: Option<String>,
    automerge: Option<bool>,
}

async fn create_task(
    State(state): State<Arc<AppState>>,
    Path(p): Path<String>,
    headers: HeaderMap,
    Json(b): Json<CreateTaskBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let spec = NewTask {
        title: b.title,
        body_md: b.body.unwrap_or_default(),
        kind: b.kind.as_deref().and_then(uwuwu_usecase::parse_task_type),
        priority: b.priority.unwrap_or_default(),
        complexity: b.complexity.unwrap_or_default(),
        automerge: b.automerge.unwrap_or(true),
        direct: false,
        depth: None,
        draft: false,
    };
    match ui.writer.create(&p, spec).await {
        Ok(r) => ok(json!({ "number": r.number, "status": "Analys" })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct PatchTaskBody {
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

async fn patch_task(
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
struct CommentBody {
    text: String,
    reply_to: Option<String>,
}

async fn post_comment(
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

#[derive(Debug, Deserialize)]
struct ReasonBody {
    reason: Option<String>,
}

async fn close_task(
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

async fn reopen_task(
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

async fn delete_task(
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

async fn restore_task(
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

async fn clear_session(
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

async fn abort_task(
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

async fn list_goals(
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
struct GoalBody {
    title: String,
    body: Option<String>,
    status: Option<String>,
}

async fn create_goal(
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
struct GoalPatch {
    title: Option<String>,
    body: Option<String>,
    status: Option<String>,
}

async fn edit_goal(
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

async fn delete_goal(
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

async fn list_crons(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    match ui.crons.masters(None).await {
        Ok(masters) => ok(json!({
            "crons": masters.iter().map(|m| json!({
                "name": uwuwu_usecase::cron_name(&m.slug),
                "slug": m.slug,
                "title": m.title,
                "schedule": uwuwu_usecase::schedule_label(&m.schedule),
                "project": m.project,
                "body": m.body,
            })).collect::<Vec<_>>()
        })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct CronBody {
    name: String,
    title: Option<String>,
    schedule: String,
    project: String,
    agent: Option<String>,
    body: Option<String>,
}

fn cron_doc(b: &CronBody, name: &str) -> String {
    format!(
        "---\ntitle: {}\nschedule: {}\nproject: {}\nagent: {}\n---\n\n{}",
        b.title.as_deref().unwrap_or(name),
        b.schedule,
        b.project,
        b.agent.as_deref().unwrap_or("developer"),
        b.body.as_deref().unwrap_or(""),
    )
}

async fn create_cron(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(b): Json<CronBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if uwuwu_usecase::parse_schedule_text(&b.schedule).is_none() {
        return err(StatusCode::BAD_REQUEST, "невалидное расписание");
    }
    let slug = format!("cron/{}/README", b.name.trim_matches('/'));
    let doc = cron_doc(&b, &b.name);
    match ui.wiki.write_doc(&slug, &doc, "cron create from UI").await {
        Ok(()) => ok(json!({ "name": b.name, "slug": slug })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn edit_cron(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(b): Json<CronBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if uwuwu_usecase::parse_schedule_text(&b.schedule).is_none() {
        return err(StatusCode::BAD_REQUEST, "невалидное расписание");
    }
    let slug = format!("cron/{name}/README");
    let doc = cron_doc(&b, &name);
    match ui.wiki.write_doc(&slug, &doc, "cron edit from UI").await {
        Ok(()) => ok(json!({ "name": name, "slug": slug })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn delete_cron(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let slug = format!("cron/{name}/README");
    match ui.wiki.read_doc_with_sha(&slug).await {
        Ok(Some(snap)) => match ui
            .wiki
            .delete_doc(&slug, &snap.blob_sha, "cron delete from UI")
            .await
        {
            Ok(_) => ok(json!({ "name": name, "deleted": true })),
            Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
        },
        Ok(None) => err(StatusCode::NOT_FOUND, &format!("cron «{name}»")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn project_of(ui: &UiState, number: i64) -> Option<String> {
    let client = ui.pg.pool().get().await.ok()?;
    let row = client
        .query_opt("SELECT project FROM tasks WHERE number = $1", &[&number])
        .await
        .ok()??;
    Some(row.get("project"))
}

/// Простая SQL-мутация ремонтного набора. Все подстановки — серверные
/// литералы (имена статусов канона, числовые id), не пользовательский текст.
async fn sql_exec(ui: &UiState, sql: &str) -> Result<(), String> {
    let client = ui.pg.pool().get().await.map_err(|e| e.to_string())?;
    client
        .execute(sql, &[])
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[allow(dead_code)]
fn _unused(_: Status) {}

//! REST API интерфейса задач (#1531 С6): доски, карточка, цели,
//! расписание, ремонтный набор владельца. Гейт — `gate_ok` из http.rs:
//! только кука oc_gate опенкода (#2318 в мастере: bearer-ветка снесена).
//! Записи идут юзкейсами писателя задач и методами адаптера с журналом.

use super::http::{gate_ok, AppState};
use crate::board::PostgresBoard;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::{CronUseCase, NewTask, SessionRouter, TaskWriteUseCase, TaskWriter, WikiRepo};

pub struct UiState {
    pub pg: Arc<PostgresBoard>,
    pub writer: Arc<TaskWriteUseCase>,
    pub sessions: Arc<SessionRouter>,
    pub wiki: Arc<dyn WikiRepo>,
    pub crons: Arc<CronUseCase>,
    /// Нативные вложения (#2374): upload и привязка по `attachment_ids`.
    pub attachments: Arc<uwuwu_usecase::AttachmentUseCase>,
    /// Blob-канал общего delete-пути вики-UI (#2414): бэкап перед сносом.
    pub blobs: Arc<uwuwu_usecase::BlobUseCase>,
    /// (project, board)
    pub boards: Vec<(String, String)>,
}

pub fn router(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/projects", get(list_projects))
        .route("/api/projects/{p}/board", get(board_view))
        .route("/api/projects/{p}/tasks", post(create_task))
        .route(
            "/api/tasks/{n}",
            get(super::ui_card::task_card)
                .patch(super::ui_write::patch_task)
                .delete(super::ui_repair::delete_task),
        )
        .route(
            "/api/tasks/{n}/comments",
            post(super::ui_comment::post_comment),
        )
        .route(
            "/api/attachments",
            post(super::ui_attachments::upload_attachment).layer(
                axum::extract::DefaultBodyLimit::max(attachment_body_cap(&state)),
            ),
        )
        .route("/api/tasks/{n}/close", post(super::ui_repair::close_task))
        .route("/api/tasks/{n}/reopen", post(super::ui_repair::reopen_task))
        .route(
            "/api/tasks/{n}/restore",
            post(super::ui_repair::restore_task),
        )
        .route("/api/tasks/{n}/abort", post(super::ui_repair::abort_task))
        .route(
            "/api/tasks/{n}/sessions/{slot}/clear",
            post(super::ui_repair::clear_session),
        )
        .route(
            "/api/projects/{p}/goals",
            get(super::ui_goals::list_goals).post(super::ui_goals::create_goal),
        )
        .route(
            "/api/projects/{p}/goals/{id}",
            patch(super::ui_goals::edit_goal).delete(super::ui_goals::delete_goal),
        )
        .route(
            "/api/crons",
            get(super::ui_crons::list_crons).post(super::ui_crons::create_cron),
        )
        .route(
            "/api/crons/{name}",
            patch(super::ui_crons::edit_cron).delete(super::ui_crons::delete_cron),
        )
        // Вики-UI (#2414): только Projects/{проект} и Experience (allowlist
        // в хендлерах); удаление — DELETE с телом {expected_sha} (Low-2).
        .route("/api/wiki/docs", get(super::ui_wiki::list_docs))
        .route(
            "/api/wiki/docs/{*slug}",
            get(super::ui_wiki::read_doc)
                .put(super::ui_wiki_write::save_doc)
                .delete(super::ui_wiki_write::delete_doc),
        )
        .route(
            "/api/devices",
            get(super::ui_devices::list_devices).post(super::ui_devices::create_device),
        )
        .route(
            "/api/devices/{id}",
            patch(super::ui_devices_edit::edit_device)
                .delete(super::ui_devices_edit::delete_device),
        )
        .route(
            "/api/devices/{id}/heartbeat",
            post(super::ui_devices_edit::heartbeat_device),
        )
        .route(
            "/api/spawn-settings",
            get(super::ui_spawn_settings::get_spawn_settings)
                .patch(super::ui_spawn_settings::patch_spawn_settings),
        )
}

/// Роут-локальный кап тела upload (#2374): ровно `attachment_max_bytes`
/// из сборки; без UI-состояния — плановые 100 МиБ (роут ответит 404).
fn attachment_body_cap(state: &Arc<AppState>) -> usize {
    state
        .ui
        .as_ref()
        .map_or(104_857_600, |u| u.attachments.attachment_max_bytes())
}

pub(crate) fn ui(state: &AppState) -> Option<Arc<UiState>> {
    state.ui.clone()
}

pub(crate) fn gate(state: &AppState, headers: &HeaderMap) -> bool {
    gate_ok(state, headers)
}

pub(crate) fn err(status: StatusCode, msg: &str) -> axum::response::Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

pub(crate) fn ok(v: Value) -> axum::response::Response {
    (StatusCode::OK, Json(v)).into_response()
}

#[derive(Debug, Deserialize)]
pub(crate) struct BoardQuery {
    closed: Option<String>,
}

/// Форма {name, description, device} общего списка (#2416, #2475):
/// у конфиг-проектов описание пустое (реестр наполняет #2424);
/// `device` — имя ноды проекта из реестра устройств: явная привязка
/// или устройство по умолчанию, иначе null. Несколько досок одного
/// проекта не плодят дублей в списке.
fn project_rows(
    boards: &[(String, String)],
    device_of: &std::collections::HashMap<String, String>,
) -> Vec<Value> {
    let mut seen = std::collections::BTreeSet::new();
    boards
        .iter()
        .filter(|(p, _)| seen.insert(p.clone()))
        .map(|(p, _)| {
            json!({
                "name": p,
                "description": "",
                "device": device_of.get(p),
            })
        })
        .collect()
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
    let mut device_of: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    match ui.pg.list_device_routes().await {
        Ok(routes) => {
            let default_name = routes
                .iter()
                .find(|r| r.is_default && r.enabled)
                .map(|r| r.name.clone());
            for route in &routes {
                for project in &route.projects {
                    device_of.insert(project.clone(), route.name.clone());
                }
            }
            for (project, _) in &ui.boards {
                device_of
                    .entry(project.clone())
                    .or_insert_with(|| default_name.clone().unwrap_or_default());
            }
            device_of.retain(|_, v| !v.is_empty());
        }
        Err(e) => {
            tracing::warn!(
                event = "projects.device_resolve_failed",
                error = %e,
                "нода проекта не разрешилась из реестра устройств"
            );
        }
    }
    // Метрики карточек проектов (S4 #2508, контракт К4): одним
    // агрегатным запросом по всем проектам, без N+1 из UI.
    // needs_attention_count — статус «Needs attention»; in_work_count —
    // группа «В работе» (GROUPS доски); total_count — все не Deleted;
    // last_activity_ms — MAX(updated_at) в мс, null без задач.
    let mut metrics: std::collections::HashMap<String, (i64, i64, i64, Option<i64>)> =
        std::collections::HashMap::new();
    if let Ok(client) = ui.pg.pool().get().await {
        let rows = client
            .query(
                "SELECT project, \
                 count(*) FILTER (WHERE status = 'Needs attention'), \
                 count(*) FILTER (WHERE status IN ('Design', 'Plan review', \
                     'In Progress', 'Result review', 'Testing', 'Testing review')), \
                 count(*), \
                 floor(extract(epoch from max(updated_at)) * 1000)::bigint \
                 FROM tasks WHERE status <> 'Deleted' GROUP BY project",
                &[],
            )
            .await;
        match rows {
            Ok(rows) => {
                for r in &rows {
                    metrics.insert(
                        r.get::<_, String>(0),
                        (r.get(1), r.get(2), r.get(3), r.get(4)),
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    event = "projects.metrics_failed",
                    error = %e,
                    "метрики карточек проектов не посчитались; UI покажет нули"
                );
            }
        }
    }
    let mut projects = project_rows(&ui.boards, &device_of);
    for row in &mut projects {
        let name = row["name"].as_str().unwrap_or_default().to_string();
        let (na, iw, total, last) = metrics.get(&name).copied().unwrap_or((0, 0, 0, None));
        row["needs_attention_count"] = json!(na);
        row["in_work_count"] = json!(iw);
        row["total_count"] = json!(total);
        row["last_activity_ms"] = json!(last);
    }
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
    let client = match crate::db::checkout(ui.pg.pool(), "api.ui").await {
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
                        "stage_slot": uwuwu_usecase::parse_status(&r.get::<_, String>("status"))
                            .stage_slot()
                            .map(uwuwu_usecase::slot_key),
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

#[derive(Debug, Deserialize)]
pub(crate) struct CreateTaskBody {
    title: String,
    body: Option<String>,
    kind: Option<String>,
    priority: Option<String>,
    complexity: Option<String>,
    depth: Option<String>,
    automerge: Option<bool>,
    direct: Option<bool>,
    draft: Option<bool>,
    statement: Option<String>,
    result: Option<String>,
    attachment_ids: Option<Vec<String>>,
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
    let kind = match b.kind.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match uwuwu_usecase::parse_task_type(raw) {
            Some(k) => Some(k),
            None => return err(StatusCode::BAD_REQUEST, &format!("неизвестный тип «{raw}»")),
        },
        _ => None,
    };
    let depth = match b.depth.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match uwuwu_usecase::parse_depth_strict(raw) {
            Ok(d) => Some(d),
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        },
        _ => None,
    };
    // Вложения: битые/чужие/привязанные id отклоняются до записи задачи
    // (#2374); привязка — тем же сабмитом сразу после создания.
    let attachment_ids =
        match super::attachment_ids::authorize_ids(&ui.attachments, &b.attachment_ids, &p).await {
            Ok(ids) => ids,
            Err(resp) => return resp,
        };
    // Явные statement/result побеждают расщепление компонованного body (#2373).
    let (split_statement, split_result) =
        uwuwu_domain::split_body(b.body.as_deref().unwrap_or_default());
    let spec = NewTask {
        title: b.title,
        statement: b.statement.unwrap_or(split_statement),
        result: b.result.unwrap_or(split_result),
        kind,
        priority: b.priority.unwrap_or_default(),
        complexity: b.complexity.unwrap_or_default(),
        automerge: b.automerge.unwrap_or(true),
        direct: b.direct.unwrap_or(false),
        depth,
        draft: b.draft.unwrap_or(false),
    };
    match crate::board::scoped_actor("owner", ui.writer.create(&p, spec)).await {
        Ok(r) => {
            let mut body = json!({ "number": r.number, "status": "Analys" });
            if let Some(warning) = super::attachment_ids::link_ids(
                &ui.attachments,
                &attachment_ids,
                r.number as i64,
                None,
                &p,
            )
            .await
            {
                body["attachments_warning"] = json!(warning);
            }
            ok(body)
        }
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

pub(crate) async fn project_of(ui: &UiState, number: i64) -> Option<String> {
    let client = crate::db::checkout(ui.pg.pool(), "api.ui").await.ok()?;
    let row = client
        .query_opt("SELECT project FROM tasks WHERE number = $1", &[&number])
        .await
        .ok()??;
    Some(row.get("project"))
}

#[cfg(test)]
mod tests {
    use super::project_rows;

    /// #2416: форма списка — оба поля, дубли досок одного проекта
    /// схлопнуты, порядок первого появления сохранён.
    #[test]
    fn project_rows_shape_and_dedup() {
        let boards = vec![
            ("uwuwu".to_string(), "Задачи uwuwu".to_string()),
            ("foilcap".to_string(), "Задачи foilcap".to_string()),
            ("uwuwu".to_string(), "Вторая доска".to_string()),
        ];
        let mut device_of = std::collections::HashMap::new();
        device_of.insert("foilcap".to_string(), "redmi".to_string());
        let rows = project_rows(&boards, &device_of);
        assert_eq!(rows.len(), 2, "дубль проекта схлопнут: {rows:?}");
        assert_eq!(rows[0]["name"], "uwuwu");
        assert_eq!(rows[0]["description"], "", "у конфиг-проекта пустое");
        assert_eq!(rows[0]["device"], serde_json::Value::Null);
        assert_eq!(rows[1]["name"], "foilcap");
        assert_eq!(rows[1]["description"], "");
        assert_eq!(rows[1]["device"], "redmi", "плашка ноды проекта (#2475)");
    }
}

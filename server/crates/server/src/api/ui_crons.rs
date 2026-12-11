//! REST-обработчики интерфейса задач (#1531 С6), часть: расписание.

use super::http::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::ui::{err, gate, ok, ui};
pub(crate) async fn list_crons(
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
pub(crate) struct CronBody {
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

pub(crate) async fn create_cron(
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

pub(crate) async fn edit_cron(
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

pub(crate) async fn delete_cron(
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


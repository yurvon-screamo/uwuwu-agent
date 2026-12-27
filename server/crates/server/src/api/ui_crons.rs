//! REST-обработчики интерфейса задач (#1531 С6), часть: расписание.

use super::http::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::AgentSlot;

use super::ui::{err, gate, ok, ui};
#[derive(Debug, Deserialize)]
pub(crate) struct CronListQuery {
    /// Фильтр по проекту (#3237): вкладка «Расписание» проекта показывает
    /// только свои кроны. Без параметра (или пустой) — все, как прежде.
    project: Option<String>,
}

pub(crate) async fn list_crons(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CronListQuery>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let filter = q.project.filter(|p| !p.is_empty());
    match ui.crons.masters(filter.as_deref()).await {
        Ok(masters) => ok(json!({
            "crons": masters.iter().map(|m| {
                let agent = match &m.agent {
                    AgentSlot::Default => "default".to_string(),
                    AgentSlot::Role(a) => uwuwu_usecase::agent_name(*a).to_string(),
                };
                let row = ui.crons.state.cron_row(uwuwu_usecase::cron_name(&m.slug));
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or_default();
                let next_fire_ms = m.schedule.next_fire_ms(now_ms, row.last_fire_ms);
                json!({
                    "name": uwuwu_usecase::cron_name(&m.slug),
                    "slug": m.slug,
                    "title": m.title,
                    "schedule": uwuwu_usecase::schedule_label(&m.schedule),
                    // Русская подпись и активность (S8 #2508, К5):
                    // запись в реестре masters + вычислен next_fire.
                    "schedule_ru": uwuwu_usecase::schedule_label_ru(&m.schedule),
                    "active": next_fire_ms.is_some(),
                    "project": m.project,
                    "agent": agent,
                    "last_fire_ms": row.last_fire_ms,
                    // Учёт отказов (#2828): счётчик + время/причина последнего.
                    "fails": row.fails,
                    "last_fail_ms": row.last_fail_ms,
                    "last_fail_reason": row.last_fail_reason,
                    "last_miss_ms": row.last_miss_ms,
                    "last_miss_reason": row.last_miss_reason,
                    "next_fire_ms": next_fire_ms,
                    "body": m.body,
                })
            }).collect::<Vec<_>>()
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

/// Маппинг ошибок записи мастера (#3254): один путь с MCP-тулами
/// (`CronUseCase::create_master` и др.), статусы — как у прежних хендлеров.
fn cron_write_response(e: uwuwu_usecase::CronWriteError) -> axum::response::Response {
    use uwuwu_usecase::CronWriteError as E;
    let status = match &e {
        E::InvalidSchedule | E::InvalidName | E::InvalidField | E::AlreadyExists(_) => {
            StatusCode::BAD_REQUEST
        }
        E::NotFound(_) => StatusCode::NOT_FOUND,
        E::RoundtripFailed(_) | E::Wiki(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    err(status, &e.to_string())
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
    let w = uwuwu_usecase::CronMasterWrite {
        title: b.title.clone(),
        schedule: b.schedule.clone(),
        project: b.project.clone(),
        agent: b.agent.clone(),
        body: b.body.clone(),
    };
    match ui.crons.create_master(&b.name, &w).await {
        Ok(slug) => ok(json!({ "name": b.name, "slug": slug })),
        Err(e) => cron_write_response(e),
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
    // REST шлёт полную форму — патч целиком задан; отсутствующий агент
    // UI-модалки означает «developer» прежнего рендера, поэтому None здесь
    // не «сохранить», а дефолт хендлера.
    let patch = uwuwu_usecase::CronMasterPatch {
        title: b.title.clone(),
        schedule: Some(b.schedule.clone()),
        project: Some(b.project.clone()),
        agent: Some(
            b.agent
                .clone()
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "developer".to_string()),
        ),
        body: b.body.clone(),
    };
    match ui.crons.edit_master(&name, &patch).await {
        Ok(slug) => ok(json!({ "name": name, "slug": slug })),
        Err(e) => cron_write_response(e),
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
    match ui.crons.delete_master(&name).await {
        Ok(_slug) => ok(json!({ "name": name, "deleted": true })),
        Err(e) => cron_write_response(e),
    }
}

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

fn fm_field_ok(v: &str) -> bool {
    !v.contains('\n') && !v.contains('\r')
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
    if !fm_field_ok(&b.name) || b.name.trim_matches('/').contains('/') {
        return err(StatusCode::BAD_REQUEST, "имя крона невалидно");
    }
    if !fm_field_ok(&b.schedule) || !fm_field_ok(&b.project) {
        return err(
            StatusCode::BAD_REQUEST,
            "поля не должны содержать переводов строк",
        );
    }
    let slug = format!("cron/{}/README", b.name.trim_matches('/'));
    match ui.wiki.read_doc(&slug).await {
        Ok(Some(_)) => {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("крон «{}» уже существует", b.name),
            )
        }
        Ok(None) => {}
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
    let doc = cron_doc(&b, &b.name);
    match ui.wiki.write_doc(&slug, &doc, "cron create from UI").await {
        Ok(()) => match verify_cron_roundtrip(&ui, &slug, &b).await {
            Ok(()) => ok(json!({ "name": b.name, "slug": slug })),
            Err(resp) => {
                // Откат: битый мастер не должен остаться в вики.
                if let Ok(Some(snap)) = ui.wiki.read_doc_with_sha(&slug).await {
                    if let Err(e) = ui
                        .wiki
                        .delete_doc(&slug, &snap.blob_sha, "cron create rollback")
                        .await
                    {
                        tracing::error!(event = "cron.rollback_failed", slug = %slug, error = %e, "Откат записи крона не выполнен — битый мастер остался в вики");
                        return err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            &format!("roundtrip не пройден; откат не выполнен: {e}"),
                        );
                    }
                }
                *resp
            }
        },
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
    if !fm_field_ok(&b.schedule) || !fm_field_ok(&b.project) {
        return err(
            StatusCode::BAD_REQUEST,
            "поля не должны содержать переводов строк",
        );
    }
    let slug = format!("cron/{name}/README");
    let old_doc = match ui.wiki.read_doc(&slug).await {
        Ok(v) => v,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let doc = cron_doc(&b, &name);
    match ui.wiki.write_doc(&slug, &doc, "cron edit from UI").await {
        Ok(()) => match verify_cron_roundtrip(&ui, &slug, &b).await {
            Ok(()) => ok(json!({ "name": name, "slug": slug })),
            Err(resp) => {
                // Откат: вернуть прежнее содержимое (или удалить новое).
                match &old_doc {
                    Some(old) => {
                        if let Err(e) = ui.wiki.write_doc(&slug, old, "cron edit rollback").await {
                            tracing::error!(event = "cron.rollback_failed", slug = %slug, error = %e, "Откат правки крона не выполнен");
                            return err(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                &format!("roundtrip не пройден; откат не выполнен: {e}"),
                            );
                        }
                    }
                    None => {
                        if let Ok(Some(snap)) = ui.wiki.read_doc_with_sha(&slug).await {
                            if let Err(e) = ui
                                .wiki
                                .delete_doc(&slug, &snap.blob_sha, "cron edit rollback")
                                .await
                            {
                                tracing::error!(event = "cron.rollback_failed", slug = %slug, error = %e, "Откат правки крона не выполнен");
                                return err(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    &format!("roundtrip не пройден; откат не выполнен: {e}"),
                                );
                            }
                        }
                    }
                }
                *resp
            }
        },
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// Round-trip проверка записи мастера тем же парсером, что читает демон.
async fn verify_cron_roundtrip(
    ui: &super::ui::UiState,
    slug: &str,
    b: &CronBody,
) -> Result<(), Box<axum::response::Response>> {
    let md = match ui.wiki.read_doc(slug).await {
        Ok(Some(md)) => md,
        Ok(None) => {
            return Err(Box::new(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cron roundtrip: мастер не читается после записи",
            )))
        }
        Err(e) => {
            return Err(Box::new(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            )))
        }
    };
    let parsed = uwuwu_usecase::parse_master(slug, &md);
    let expected = uwuwu_usecase::parse_schedule_text(&b.schedule);
    let want_title = b.title.as_deref().unwrap_or("");
    let want_agent = b.agent.as_deref().unwrap_or("developer");
    let got_agent = parsed.as_ref().map(|m| match &m.agent {
        uwuwu_domain::AgentSlot::Default => "default".to_string(),
        uwuwu_domain::AgentSlot::Role(a) => uwuwu_usecase::agent_name(*a).to_string(),
    });
    match (parsed, expected) {
        (Some(m), Some(exp))
            if m.schedule == exp
                && m.project == b.project
                && (want_title.is_empty() || m.title == want_title)
                && got_agent.as_deref() == Some(want_agent)
                && m.body.trim() == b.body.as_deref().unwrap_or("").trim() =>
        {
            Ok(())
        }
        _ => Err(Box::new(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "cron roundtrip: записанный мастер не парсится обратно с теми же полями",
        ))),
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

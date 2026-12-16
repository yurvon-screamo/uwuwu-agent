//! REST-обработчики интерфейса задач (#1531 С6): ремонтный набор карточки.
//! Все мутации идут методами адаптера (транзакция + журнал событий с актором
//! owner/system), без прямых SQL в обработчиках.

use super::http::AppState;
use super::ui::{err, gate, ok, project_of, ui};
use crate::board::{family_slot, Repair};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::Slot;
use uwuwu_usecase::{TaskBoardRepo, TaskWriter};

#[derive(Debug, Deserialize)]
pub(crate) struct ReasonBody {
    reason: Option<String>,
    attachment_ids: Option<Vec<String>>,
}

/// Вложения причины (#2374 ревью Common-2): разбор и проверка до
/// мутации; без ids — пусто и проект не нужен.
#[allow(clippy::result_large_err)]
async fn authorize_reason_ids(
    ui_state: &super::ui::UiState,
    n: i64,
    raw: &Option<Vec<String>>,
) -> Result<(Vec<uwuwu_domain::AttachmentId>, String), axum::response::Response> {
    let has_ids = raw.as_ref().is_some_and(|v| !v.is_empty());
    if !has_ids {
        return Ok((Vec::new(), String::new()));
    }
    let project = match project_of(ui_state, n).await {
        Some(p) => p,
        None => return Err(err(StatusCode::NOT_FOUND, &format!("task #{n}"))),
    };
    let ids = super::attachment_ids::authorize_ids(&ui_state.attachments, raw, &project).await?;
    Ok((ids, project))
}

async fn link_reason(
    ui_state: &super::ui::UiState,
    n: i64,
    ids: &[uwuwu_domain::AttachmentId],
    comment: Option<i64>,
    project: &str,
) -> Option<String> {
    super::attachment_ids::link_ids(&ui_state.attachments, ids, n, comment, project).await
}

fn repair_response(n: i64, r: Repair, ok_status: &str) -> axum::response::Response {
    match r {
        Repair::Done => ok(json!({ "number": n, "status": ok_status })),
        Repair::NotFound => err(StatusCode::NOT_FOUND, &format!("task #{n}")),
        Repair::AlreadyDeleted => err(StatusCode::BAD_REQUEST, &format!("task #{n} уже удалена")),
        Repair::NotDeleted => err(StatusCode::BAD_REQUEST, &format!("task #{n} не удалена")),
        Repair::WrongStatus => err(
            StatusCode::BAD_REQUEST,
            &format!("task #{n} не в Done — возвращать нечего"),
        ),
    }
}

async fn reason_comment(
    ui_state: &super::ui::UiState,
    n: i64,
    reason: Option<&str>,
) -> Result<Option<i64>, Box<axum::response::Response>> {
    if let Some(text) = reason.filter(|r| !r.trim().is_empty()) {
        return match ui_state
            .pg
            // Ответ владельца из модалки — его комментарий (#2395), не system.
            .post_comment_as(n as u64, text, "owner", None)
            .await
        {
            Ok(posted) => Ok(posted.database_id.map(|v| v as i64)),
            Err(e) => Err(Box::new(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            ))),
        };
    }
    Ok(None)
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
    let (ids, project) = match authorize_reason_ids(&ui, n, &b.attachment_ids).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Причина модалки — часть решения о закрытии (#2497): непустая
    // причина проводит явное отклонение под гардом молчаливого Done;
    // комментарий причины пишется прежним путём после закрытия.
    match crate::board::scoped_actor(
        "owner",
        ui.writer
            .close_with_reason(n as u64, false, b.reason.as_deref()),
    )
    .await
    {
        Ok(()) => {
            let mut body = json!({ "number": n, "status": "Done" });
            let mut comment_id = None;
            match reason_comment(&ui, n, b.reason.as_deref()).await {
                Ok(id) => comment_id = id,
                // Задача уже закрыта: отказ причины — предупреждение, не ошибка
                // (повторный close клиентом упрётся в гард Done).
                Err(_resp) => body["reason_warning"] = json!("причина закрытия не записана"),
            }
            if let Some(w) = link_reason(&ui, n, &ids, comment_id, &project).await {
                body["attachments_warning"] = json!(w);
            }
            ok(body)
        }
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
    // #2608: окно причины обязательно — пустая причина отказывается
    // до мутации (судья can_reopen — домен, причина уже проверена).
    if b.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "возврат в работу из Done требует причину (#2608): укажите причину в окне",
        );
    }
    let (ids, project) = match authorize_reason_ids(&ui, n, &b.attachment_ids).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match ui.pg.reopen_row(n as u64, "owner").await {
        Ok(r) => {
            let resp = repair_response(n, r, "In Progress");
            if r == Repair::Done {
                match reason_comment(&ui, n, b.reason.as_deref()).await {
                    Ok(comment_id) => {
                        if let Some(w) = link_reason(&ui, n, &ids, comment_id, &project).await {
                            return ok(json!({
                                "number": n,
                                "status": "In Progress",
                                "attachments_warning": w,
                            }));
                        }
                    }
                    Err(resp) => {
                        // Статус уже сменён: вложения линкуем всё равно
                        // (ревью Common-5 по аналогии), ошибка причины — 500.
                        let _ = link_reason(&ui, n, &ids, None, &project).await;
                        return *resp;
                    }
                }
            }
            resp
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub(crate) async fn delete_task(
    State(state): State<Arc<AppState>>,
    Path(n): Path<i64>,
    headers: HeaderMap,
    body: Option<Json<ReasonBody>>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let (ids, project) = match authorize_reason_ids(
        &ui,
        n,
        &body.as_ref().and_then(|b| b.0.attachment_ids.clone()),
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // #2608: удаление только с причиной — отказ до мутации.
    let reason_text = body.as_ref().and_then(|b| b.0.reason.clone());
    if reason_text.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "удаление требует причину (#2608): укажите причину в окне «Удалить»",
        );
    }
    match ui.pg.soft_delete(n as u64, "owner").await {
        Ok(Repair::Done) => {
            let reason = body.and_then(|b| b.0.reason);
            let mut resp_body = json!({ "number": n, "status": "Deleted" });
            let mut comment_id = None;
            match reason_comment(&ui, n, reason.as_deref()).await {
                Ok(id) => comment_id = id,
                Err(_) => resp_body["reason_warning"] = json!("причина удаления не записана"),
            }
            // Строка задачи после soft_delete жива: линковка по FK валидна,
            // вложение остаётся при задаче (восстановление покажет полосу).
            if let Some(w) = link_reason(&ui, n, &ids, comment_id, &project).await {
                resp_body["attachments_warning"] = json!(w);
            }
            ok(resp_body)
        }
        Ok(r) => repair_response(n, r, "Deleted"),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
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
    match ui.pg.restore_row_repair(n as u64, "owner").await {
        Ok(r) => repair_response(n, r, "restored"),
        // Отказ предохранителей Review (#2482) / гейта доставки
        // ветки (#2610, restore в Done) — рецепт владельцу, не 500.
        Err(e)
            if e.to_string().contains(uwuwu_domain::REVIEW_REFUSAL_MARK)
                || e.to_string()
                    .contains(crate::board::delivery_guard::DELIVERY_REFUSAL_MARK) =>
        {
            err(StatusCode::BAD_REQUEST, &e.to_string())
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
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
    match crate::board::scoped_actor("owner", ui.pg.clear_session("", n as u64, slot)).await {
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
    let client = match crate::db::checkout(ui.pg.pool(), "api.ui_repair").await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let status_row = client
        .query_opt("SELECT status FROM tasks WHERE number = $1", &[&n])
        .await;
    let status = match status_row {
        Ok(Some(r)) => uwuwu_usecase::parse_status(&r.get::<_, String>("status")),
        Ok(None) => return err(StatusCode::NOT_FOUND, &format!("task #{n}")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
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
    // семейный слот хранится под ключом dev (Design|Dev делят ячейку)
    let key = uwuwu_usecase::slot_key(family_slot(slot));
    let session_row = client
        .query_opt(
            "SELECT session_id FROM task_sessions WHERE number = $1 AND slot = $2 AND cleared_at IS NULL ORDER BY id DESC LIMIT 1",
            &[&n, &key],
        )
        .await;
    let session_id = match session_row {
        Ok(Some(r)) => r.get::<_, String>("session_id"),
        Ok(None) => {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("слот {} пуст", uwuwu_usecase::slot_key(slot)),
            )
        }
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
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

#[cfg(test)]
#[path = "ui_repair_tests.rs"]
mod ui_repair_tests;

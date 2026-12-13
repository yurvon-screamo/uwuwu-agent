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
}

fn repair_response(n: i64, r: Repair, ok_status: &str) -> axum::response::Response {
    match r {
        Repair::Done => ok(json!({ "number": n, "status": ok_status })),
        Repair::NotFound => err(StatusCode::NOT_FOUND, &format!("task #{n}")),
        Repair::AlreadyDeleted => err(StatusCode::BAD_REQUEST, &format!("task #{n} уже удалена")),
        Repair::NotDeleted => err(StatusCode::BAD_REQUEST, &format!("task #{n} не удалена")),
        Repair::WrongStatus => err(
            StatusCode::BAD_REQUEST,
            &format!("task #{n} не в Done/Deleted — возвращать нечего"),
        ),
    }
}

async fn reason_comment(
    ui_state: &super::ui::UiState,
    n: i64,
    reason: Option<&str>,
) -> Result<(), Box<axum::response::Response>> {
    if let Some(text) = reason.filter(|r| !r.trim().is_empty()) {
        if let Err(e) = ui_state
            .pg
            // Ответ владельца из модалки — его комментарий (#2395), не system.
            .post_comment_as(n as u64, text, "owner", None)
            .await
        {
            return Err(Box::new(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            )));
        }
    }
    Ok(())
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
    match crate::board::scoped_actor("owner", ui.writer.close(n as u64, false)).await {
        Ok(()) => match reason_comment(&ui, n, b.reason.as_deref()).await {
            Ok(()) => ok(json!({ "number": n, "status": "Done" })),
            // Задача уже закрыта: отказ причины — предупреждение, не ошибка
            // (повторный close клиентом упрётся в гард Done).
            Err(_resp) => ok(
                json!({ "number": n, "status": "Done", "reason_warning": "причина закрытия не записана" }),
            ),
        },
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
    match ui.pg.reopen_row(n as u64, "owner").await {
        Ok(r) => {
            let resp = repair_response(n, r, "In Progress");
            if r == Repair::Done {
                if let Err(resp) = reason_comment(&ui, n, b.reason.as_deref()).await {
                    return *resp;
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
    match ui.pg.soft_delete(n as u64, "owner").await {
        Ok(Repair::Done) => {
            let reason = body.and_then(|b| b.0.reason);
            match reason_comment(&ui, n, reason.as_deref()).await {
                Ok(()) => repair_response(n, Repair::Done, "Deleted"),
                Err(_) => ok(json!({
                    "number": n,
                    "status": "Deleted",
                    "reason_warning": "причина удаления не записана",
                })),
            }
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
    let client = match ui.pg.pool().get().await {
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

//! REST-обработчики интерфейса задач (#1531 С6): правки карточки и
//! комментарии владельца. Валидация значений — строго на границе:
//! неизвестный статус/depth/kind отклоняется, а не молча теряется.

use super::http::AppState;
use super::ui::{err, gate, ok, project_of, ui};
use crate::board::Repair;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::Status;
use uwuwu_usecase::{TaskPatch, TaskWriter};

/// Строгий разбор статуса по каноническим и легаси-именам носителя.
fn parse_status_strict(raw: &str) -> Option<Status> {
    const ALL: [Status; 15] = [
        Status::Draft,
        Status::Analys,
        Status::ReviewAnalys,
        Status::Todo,
        Status::Design,
        Status::ReviewPlan,
        Status::InProgress,
        Status::ReviewResult,
        Status::Testing,
        Status::ReviewTesting,
        Status::UserReview,
        Status::Done,
        Status::NeedsAttention,
        Status::Wait,
        Status::Deleted,
    ];
    ALL.into_iter()
        .find(|s| uwuwu_usecase::status_names(*s).contains(&raw.trim()))
}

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
    direct: Option<bool>,
    owner_answer: Option<String>,
    override_status: Option<bool>,
    attachment_ids: Option<Vec<String>>,
}

/// Строгая валидация полей патча до любых мутаций (Common-1 ревью):
/// неизвестный статус/depth/kind отклоняется, а не молча теряется.
type PatchFields = (
    Option<Status>,
    Option<uwuwu_domain::Depth>,
    Option<uwuwu_domain::TaskType>,
);

fn validate_patch_fields(b: &PatchTaskBody) -> Result<PatchFields, String> {
    let status = match b.status.as_deref() {
        Some(raw) => match parse_status_strict(raw) {
            Some(s) => Some(s),
            None => return Err(format!("неизвестный статус «{raw}»")),
        },
        None => None,
    };
    let depth = match b.depth.as_deref() {
        Some(raw) => Some(uwuwu_usecase::parse_depth_strict(raw)?),
        None => None,
    };
    let kind = match b.kind.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match uwuwu_usecase::parse_task_type(raw) {
            Some(k) => Some(k),
            None => return Err(format!("неизвестный тип «{raw}»")),
        },
        _ => None,
    };
    Ok((status, depth, kind))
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
    // Вложения причины (#2374): проверка до любой мутации, привязка
    // после — к задаче и (если причина записана комментарием) к нему.
    let attachment_ids =
        match super::attachment_ids::authorize_ids(&ui.attachments, &b.attachment_ids, &project)
            .await
        {
            Ok(ids) => ids,
            Err(resp) => return resp,
        };
    let (status, depth, kind) = match validate_patch_fields(&b) {
        Ok(v) => v,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if b.override_status == Some(true) {
        let Some(status) = status else {
            return err(StatusCode::BAD_REQUEST, "override_status без status");
        };
        return apply_override(&ui, n, status, &attachment_ids, &project).await;
    }
    // Текст ответа до мутации: после успешного перехода записывается
    // комментарием владельца (#2395, слово владельца: ответы из модалок —
    // его комментарий, а не молчаливый гейт).
    let answer_text = b.owner_answer.clone();
    let patch = TaskPatch {
        status,
        branch: b.branch,
        pr: b.pr,
        priority: b.priority,
        complexity: b.complexity,
        title: b.title,
        automerge: b.automerge,
        depth,
        direct: b.direct,
        kind,
        owner_answer: b.owner_answer,
        verdict: None,
    };
    match crate::board::scoped_actor("owner", ui.writer.edit(&project, n as u64, patch)).await {
        Ok(receipt) => {
            let mut answer_comment: Option<i64> = None;
            let mut reason_warning: Option<String> = None;
            if !receipt.owner_answer_ignored {
                if let Some(text) = answer_text.filter(|t| !t.trim().is_empty()) {
                    match super::ui_comment::post_answer_comment(&ui, n, &text).await {
                        Ok(id) => answer_comment = id,
                        // Без раннего return: вложения линкуются всё равно
                        // (ревью Common-5), оба warning уезжают в теле.
                        Err(e) => reason_warning = Some(format!("причина не записана: {e}")),
                    }
                }
            }
            let mut body = json!({ "number": n, "updated": true });
            if let Some(w) = reason_warning {
                body["reason_warning"] = json!(w);
            }
            if let Some(warning) = super::attachment_ids::link_ids(
                &ui.attachments,
                &attachment_ids,
                n,
                answer_comment,
                &project,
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

/// Override-ветка патча (#2374: вложения линкуются и здесь).
async fn apply_override(
    ui: &super::ui::UiState,
    n: i64,
    status: Status,
    attachment_ids: &[uwuwu_domain::AttachmentId],
    project: &str,
) -> axum::response::Response {
    match ui.pg.override_status(n as u64, status, "owner").await {
        Ok(Repair::Done) => {
            let mut body = json!({ "number": n, "status": uwuwu_usecase::status_name(status) });
            if let Some(warning) =
                super::attachment_ids::link_ids(&ui.attachments, attachment_ids, n, None, project)
                    .await
            {
                body["attachments_warning"] = json!(warning);
            }
            ok(body)
        }
        Ok(Repair::NotFound) => err(StatusCode::NOT_FOUND, &format!("task #{n}")),
        Ok(_) => err(StatusCode::BAD_REQUEST, "override не применён"),
        // Отказ предохранителей Review (#2482) / молчаливого Done
        // (#2497) / гейта доставки ветки (#2610) — рецепт владельцу, не 500.
        Err(e)
            if e.to_string()
                .contains(crate::board::review_guard::REVIEW_REFUSAL_MARK)
                || e.to_string()
                    .contains(crate::board::close_guard::CLOSE_REFUSAL_MARK)
                || e.to_string()
                    .contains(crate::board::delivery_guard::DELIVERY_REFUSAL_MARK) =>
        {
            err(StatusCode::BAD_REQUEST, &e.to_string())
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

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
    let attachment_ids = match super::ui_attachments::parse_attachment_ids(&b.attachment_ids) {
        Ok(ids) => ids,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if let Err(resp) =
        super::ui_attachments::validate_ids(&ui.attachments, &attachment_ids, &project).await
    {
        return resp;
    }
    // Строгая валидация до любых мутаций (Common-1 ревью).
    let status = match b.status.as_deref() {
        Some(raw) => match parse_status_strict(raw) {
            Some(s) => Some(s),
            None => {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!("неизвестный статус «{raw}»"),
                )
            }
        },
        None => None,
    };
    let depth = match b.depth.as_deref() {
        Some(raw) => match uwuwu_usecase::parse_depth_strict(raw) {
            Ok(d) => Some(d),
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        },
        None => None,
    };
    let kind = match b.kind.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match uwuwu_usecase::parse_task_type(raw) {
            Some(k) => Some(k),
            None => return err(StatusCode::BAD_REQUEST, &format!("неизвестный тип «{raw}»")),
        },
        _ => None,
    };
    if b.override_status == Some(true) {
        let Some(status) = status else {
            return err(StatusCode::BAD_REQUEST, "override_status без status");
        };
        return match ui.pg.override_status(n as u64, status, "owner").await {
            Ok(Repair::Done) => {
                let mut body = json!({ "number": n, "status": uwuwu_usecase::status_name(status) });
                if let Some(warning) = super::ui_attachments::link_ids(
                    &ui.attachments,
                    &attachment_ids,
                    n,
                    None,
                    &project,
                )
                .await
                {
                    body["attachments_warning"] = json!(warning);
                }
                ok(body)
            }
            Ok(Repair::NotFound) => err(StatusCode::NOT_FOUND, &format!("task #{n}")),
            Ok(_) => err(StatusCode::BAD_REQUEST, "override не применён"),
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        };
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
            if !receipt.owner_answer_ignored {
                if let Some(text) = answer_text.filter(|t| !t.trim().is_empty()) {
                    match ui.pg.post_comment_as(n as u64, &text, "owner", None).await {
                        Ok(posted) => {
                            answer_comment = posted.database_id.map(|v| v as i64);
                        }
                        Err(e) => {
                            return ok(json!({
                                "number": n,
                                "updated": true,
                                "reason_warning": format!("причина не записана: {e}"),
                            }));
                        }
                    }
                }
            }
            let mut body = json!({ "number": n, "updated": true });
            if let Some(warning) = super::ui_attachments::link_ids(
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

#[derive(Debug, Deserialize)]
pub(crate) struct CommentBody {
    text: String,
    reply_to: Option<String>,
    attachment_ids: Option<Vec<String>>,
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
    let project = match project_of(&ui, n).await {
        Some(p) => p,
        None => return err(StatusCode::NOT_FOUND, &format!("task #{n}")),
    };
    // Вложения комментария (#2374): проверка до записи носителя.
    let attachment_ids = match super::ui_attachments::parse_attachment_ids(&b.attachment_ids) {
        Ok(ids) => ids,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if let Err(resp) =
        super::ui_attachments::validate_ids(&ui.attachments, &attachment_ids, &project).await
    {
        return resp;
    }
    let reply_to = match b.reply_to.as_deref() {
        Some(raw) => match raw.trim().parse::<i64>() {
            Ok(v) => Some(v),
            Err(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!("reply_to «{raw}» не является id комментария"),
                )
            }
        },
        None => None,
    };
    match ui
        .pg
        .post_comment_as(n as u64, &b.text, "owner", reply_to)
        .await
    {
        Ok(posted) => {
            let mut body = json!({ "id": posted.database_id, "node_id": posted.node_id });
            if let Some(warning) = super::ui_attachments::link_ids(
                &ui.attachments,
                &attachment_ids,
                n,
                posted.database_id.map(|v| v as i64),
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

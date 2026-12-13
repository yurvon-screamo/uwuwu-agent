//! REST-обработчик комментария владельца (#1531 С6, #2374): вложения
//! проверяются до записи, линкуются с id записанного комментария.

use super::http::AppState;
use super::ui::{err, gate, ok, project_of, ui};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub(crate) struct CommentBody {
    text: String,
    reply_to: Option<String>,
    attachment_ids: Option<Vec<String>>,
    /// Канал комментария (#2399): пусто — по актору (owner → user);
    /// ответ наследует канал цели. System владельцу запрещён.
    channel: Option<String>,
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
    let attachment_ids =
        match super::attachment_ids::authorize_ids(&ui.attachments, &b.attachment_ids, &project)
            .await
        {
            Ok(ids) => ids,
            Err(resp) => return resp,
        };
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
    let channel = match b.channel.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match uwuwu_usecase::parse_channel_strict(raw) {
            Ok(uwuwu_usecase::CommentChannel::System) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "канал «system» зарезервирован за конвейером",
                )
            }
            Ok(c) => Some(c),
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        },
        _ => None,
    };
    match ui
        .pg
        .post_comment_as_channel(n as u64, &b.text, "owner", reply_to, channel)
        .await
    {
        Ok(posted) => {
            let mut body = json!({ "id": posted.database_id, "node_id": posted.node_id });
            if let Some(warning) = super::attachment_ids::link_ids(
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

/// Причина перехода — комментарий владельца (#2395): id записанного
/// комментария для привязки вложений (#2374), Err — текст для warning.
pub(crate) async fn post_answer_comment(
    ui: &super::ui::UiState,
    n: i64,
    text: &str,
) -> Result<Option<i64>, String> {
    ui.pg
        .post_comment_as(n as u64, text, "owner", None)
        .await
        .map(|posted| posted.database_id.map(|v| v as i64))
        .map_err(|e| e.to_string())
}

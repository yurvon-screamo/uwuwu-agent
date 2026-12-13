//! Привязка вложений в пишущих путях UI (#2374): разбор ids,
//! проверка до записи носителя, линковка после. Вынесено из
//! ui_attachments.rs под размерный канон.

use super::ui::err;
use axum::http::StatusCode;
use uwuwu_domain::AttachmentId;
use uwuwu_usecase::AttachmentUseCase;

/// Разбор `attachment_ids` пишущих путей: битый uuid — отказ до записи.
pub(crate) fn parse_attachment_ids(raw: &Option<Vec<String>>) -> Result<Vec<AttachmentId>, String> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    raw.iter()
        .map(|s| AttachmentId::parse(s).ok_or_else(|| format!("attachment_id «{s}» is not a uuid")))
        .collect()
}

/// Предварительная проверка ссылочности до мутации носителя (400).
#[allow(clippy::result_large_err)]
pub(crate) async fn validate_ids(
    att: &AttachmentUseCase,
    ids: &[AttachmentId],
    project: &str,
) -> Result<(), axum::response::Response> {
    if ids.is_empty() {
        return Ok(());
    }
    att.validate_linkable(ids, project)
        .await
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e.to_string()))
}

/// Привязка после успешной записи носителя: отказ линковки не откатывает
/// уже записанное (план, single-owner контур) — возвращается warning.
pub(crate) async fn link_ids(
    att: &AttachmentUseCase,
    ids: &[AttachmentId],
    task: i64,
    comment: Option<i64>,
    project: &str,
) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    match att.link(ids, task, comment, project).await {
        Ok(()) => None,
        Err(e) => Some(format!("вложения не привязаны: {e}")),
    }
}

/// Разбор + проверка ссылочности одним вызовом пишущих путей (400).
#[allow(clippy::result_large_err)]
pub(crate) async fn authorize_ids(
    att: &AttachmentUseCase,
    raw: &Option<Vec<String>>,
    project: &str,
) -> Result<Vec<AttachmentId>, axum::response::Response> {
    let ids = parse_attachment_ids(raw).map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
    validate_ids(att, &ids, project).await?;
    Ok(ids)
}

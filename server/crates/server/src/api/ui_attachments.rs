//! HTTP-контур нативных вложений (#2374): публичная отдача
//! `GET /attachments/{id}` без гейта (capability URL), загрузка
//! `POST /api/attachments` за гейт-кукой и привязка `attachment_ids`
//! в пишущих путях UI. Записи остаются за гейтами, отдача — нет.

use super::http::AppState;
use super::ui::{err, gate, ok, project_of, ui};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::AttachmentId;
use uwuwu_usecase::{AttachmentState, AttachmentUseCase, UsecaseError};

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

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Заголовки отдачи по форматам плана: картинки и pdf — inline; svg —
/// только скачиванием (скриптовый вектор внутри origin не отдаём);
/// прочее — octet-stream с Content-Disposition и именем файла.
fn serve_headers(content_type: &str, filename: &str) -> HeaderMap {
    let (ctype, disposition) = match content_type {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf" => {
            (content_type, None)
        }
        "image/svg+xml" => ("image/svg+xml", Some("attachment")),
        _ => ("application/octet-stream", Some("attachment")),
    };
    let mut headers = HeaderMap::new();
    let mut put = |name: axum::http::HeaderName, value: &str| {
        if let Ok(v) = axum::http::HeaderValue::from_str(value) {
            headers.insert(name, v);
        }
    };
    put(header::CONTENT_TYPE, ctype);
    put(header::CACHE_CONTROL, "public, max-age=31536000, immutable");
    put(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(kind) = disposition {
        let fallback: String = filename
            .chars()
            .map(|c| {
                if c == '"' || c == '\\' || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .filter(|c| c.is_ascii() && !c.is_control())
            .collect();
        put(
            header::CONTENT_DISPOSITION,
            &format!(
                "{kind}; filename=\"{}\"; filename*=UTF-8''{}",
                if fallback.is_empty() {
                    "file"
                } else {
                    &fallback
                },
                percent_encode(filename)
            ),
        );
    }
    headers
}

/// GET /attachments/{id}: без гейта и без подписи. Неизвестный id и
/// `pending` (в обоих состояниях объекта) — 404.
pub(crate) async fn serve_attachment(
    State(state): State<Arc<AppState>>,
    Path(raw): Path<String>,
) -> axum::response::Response {
    let Some(att) = &state.attachments else {
        return err(StatusCode::NOT_FOUND, "attachments unavailable");
    };
    let Some(id) = AttachmentId::parse(&raw) else {
        return err(StatusCode::NOT_FOUND, "unknown attachment");
    };
    let meta = match att.meta(&id).await {
        Ok(m) => m,
        Err(_) => return err(StatusCode::NOT_FOUND, "unknown attachment"),
    };
    if meta.state != AttachmentState::Ready {
        return err(StatusCode::NOT_FOUND, "attachment is not confirmed yet");
    }
    match att.bytes(&id).await {
        Ok((meta, bytes)) => {
            let headers = serve_headers(&meta.content_type, &meta.filename);
            (StatusCode::OK, headers, Body::from(bytes)).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct UploadQuery {
    filename: Option<String>,
    task: Option<i64>,
    project: Option<String>,
}

/// POST /api/attachments?filename=…&task={n}|project=… за гейт-кукой:
/// сырое тело — файл целиком (роут-локальный кап 100 МиБ в ui.rs).
pub(crate) async fn upload_attachment(
    State(state): State<Arc<AppState>>,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let filename = q.filename.as_deref().unwrap_or_default().trim().to_string();
    if filename.is_empty() {
        return err(StatusCode::BAD_REQUEST, "query filename is required");
    }
    let project = match q.task {
        Some(n) => match project_of(&ui, n).await {
            Some(p) => p,
            None => return err(StatusCode::NOT_FOUND, &format!("task #{n}")),
        },
        None => match q.project.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "project is required for a hanging attachment (no task)",
                )
            }
        },
    };
    match ui
        .attachments
        .place(
            &filename,
            &body,
            &project,
            q.task.map(|n| n as u64),
            "owner",
        )
        .await
    {
        Ok(receipt) => {
            let url = ui
                .attachments
                .public_url(&receipt.id)
                .unwrap_or_else(|_| AttachmentUseCase::public_path(&receipt.id));
            ok(json!({
                "id": receipt.id.as_str(),
                "url": url,
                "filename": receipt.filename,
                "content_type": receipt.content_type,
                "size": receipt.size,
            }))
        }
        Err(UsecaseError::BlobTooBig(m)) => err(StatusCode::PAYLOAD_TOO_LARGE, &m),
        Err(UsecaseError::BlobNotConfigured(m)) => err(StatusCode::SERVICE_UNAVAILABLE, &m),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[cfg(test)]
#[path = "ui_attachments_tests.rs"]
mod ui_attachments_tests;

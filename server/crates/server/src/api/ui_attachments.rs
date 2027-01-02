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
use futures_core::Stream;
use serde::Deserialize;
use serde_json::json;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use uwuwu_domain::AttachmentId;
use uwuwu_usecase::{AttachmentState, AttachmentUseCase, UsecaseError};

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
        // Неизвестный id — 404; падение носителя метаданных — 503,
        // а не маскировка под «нет такого вложения» (ревью Low-3).
        Err(uwuwu_usecase::UsecaseError::Blob(msg)) if msg.contains("not found") => {
            return err(StatusCode::NOT_FOUND, "unknown attachment");
        }
        Err(e) => return err(StatusCode::SERVICE_UNAVAILABLE, &e.to_string()),
    };
    if meta.state != AttachmentState::Ready {
        return err(StatusCode::NOT_FOUND, "attachment is not confirmed yet");
    }
    // Потоковая отдача (#2484): тело — стрим носителя, файл не
    // материализуется в память. Content-Length — из declared стрима.
    match att.open_ready(&id).await {
        Ok((meta, declared, mut stream)) => {
            // Первая порция — до коммита 200 (#3183): ошибка хранилища,
            // пришедшая внутри потока (InvalidAccessKeyId 25.12.2026),
            // оформляется ответом сервера 503, а не XML хранилища в теле 200.
            let first = std::future::poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
            if let Some(Err(e)) = &first {
                tracing::warn!(
                    event = "attachment.stream_failed",
                    id = %meta.id.as_str(),
                    error = %e,
                    "Первая порция потока вложения отказала — хранилище недоступно"
                );
                return err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "attachment storage unavailable",
                );
            }
            let mut headers = serve_headers(&meta.content_type, &meta.filename);
            // Длина — из живого объекта (declared стрима), не из меты:
            // мета могла разойтись с объектом при перезаписи по ключу.
            if let Some(size) = declared.or(meta.size) {
                if let Ok(v) = axum::http::HeaderValue::from_str(&size.to_string()) {
                    headers.insert(header::CONTENT_LENGTH, v);
                }
            }
            let chained = FirstChunkStream {
                first,
                rest: stream,
            };
            (StatusCode::OK, headers, Body::from_stream(chained)).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// Стрим отдачи с уже прочитанной первой порцией (#3183): peek до коммита
/// статуса не теряет и не дублирует чанк.
struct FirstChunkStream {
    first: Option<uwuwu_usecase::UsecaseResult<bytes::Bytes>>,
    rest: uwuwu_usecase::BlobStream,
}

impl Stream for FirstChunkStream {
    type Item = uwuwu_usecase::UsecaseResult<bytes::Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        if let Some(first) = self.first.take() {
            return Poll::Ready(Some(first));
        }
        Pin::new(&mut self.rest).poll_next(cx)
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

//! Запись и удаление вики-UI (#2414): общий проверяемый путь с MCP
//! (`DocsWriteUseCase`/`DocsDeleteUseCase`), allowlist — как в
//! `ui_wiki` до чтения стора.

use super::http::AppState;
use super::ui_wiki::{allowed, context_project, gate_ui, write_error};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_usecase::docs_delete::{
    guard as delete_guard, DeleteRefusal, DeleteRequest, DocsDeleteUseCase,
};
use uwuwu_usecase::{
    fm_guard, jst_stamp, sanitize_slug, Clock, DocsWriteUseCase, ExpectedSha, WikiRepo,
    WriteRequest,
};

#[derive(Debug, Deserialize)]
pub(crate) struct SaveBody {
    title: String,
    body: Option<String>,
    /// Отсутствует — новый документ (ожидается отсутствие слага);
    /// присутствует (даже пустой) — sha открытого документа.
    expected_sha: Option<String>,
    /// Исходный слаг при перемещении сменой пути в форме.
    move_from: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeleteBody {
    expected_sha: String,
}

fn now_stamp() -> String {
    jst_stamp(crate::clock::SystemClock.now_ms())
}

/// Сборка документа формы: fm существующего (или исходного при
/// перемещении) с заменой только title и свежим lastmod — `fm_guard`
/// Low-1: title сериализуется тем же `yaml_scalar`, пустой заголовок
/// отказан вызывающим до чтения стора.
async fn assemble(
    wiki: &dyn WikiRepo,
    source_slug: Option<&str>,
    title: &str,
    body: &str,
    now: &str,
) -> Result<String, axum::response::Response> {
    let existing = match source_slug {
        Some(s) => match wiki.read_doc_snapshot(s).await {
            Ok(snap) => snap.map(|x| x.content),
            Err(e) => {
                return Err(super::ui::err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &e.to_string(),
                ))
            }
        },
        None => None,
    };
    Ok(fm_guard::with_title(existing.as_deref(), title, body, now))
}

pub(crate) async fn save_doc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    axum::Json(b): axum::Json<SaveBody>,
) -> axum::response::Response {
    let ui = match gate_ui(&state, &headers) { Ok(u) => u, Err(r) => return r };
    let slug = sanitize_slug(&slug);
    if !allowed(&ui, &slug) {
        return super::ui::err(StatusCode::FORBIDDEN, "wiki slug outside Projects/Experience");
    }
    if b.title.trim().is_empty() {
        return super::ui::err(StatusCode::UNPROCESSABLE_ENTITY, "title is required");
    }
    let body = b.body.unwrap_or_default();
    let now = now_stamp();
    let move_from = b.move_from.as_deref().map(sanitize_slug).filter(|s| !s.is_empty());
    let is_move = move_from.as_deref().is_some_and(|f| f != slug);
    if is_move && !allowed(&ui, move_from.as_deref().expect("is_move")) {
        return super::ui::err(StatusCode::FORBIDDEN, "wiki slug outside Projects/Experience");
    }
    // Перемещение: цель — Absent, fm берётся от исходного документа;
    // правка: Sha открытого, fm — от него же; создание: Absent, fm новый.
    let expected = if is_move {
        ExpectedSha::Absent
    } else {
        match &b.expected_sha {
            Some(sha) => ExpectedSha::Sha(sha.clone()),
            None => ExpectedSha::Absent,
        }
    };
    let source: Option<String> = if is_move {
        move_from.clone()
    } else if b.expected_sha.is_some() {
        Some(slug.clone())
    } else {
        None
    };
    let content = match assemble(ui.wiki.as_ref(), source.as_deref(), &b.title, &body, &now).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let request = WriteRequest {
        slug: slug.clone(),
        content,
        message: format!("write: {slug}"),
        expected,
    };
    let usecase = DocsWriteUseCase::new(ui.wiki.clone());
    if let Err(e) = usecase.write(request, &now).await {
        return write_error(&e);
    }
    // Перемещение: новый документ записан; старый сносится тем же
    // общим путём с ожидаемым sha. Отказ удаления — честный ответ с
    // warning, оба документа остаются в дереве (плановый половинчатый исход).
    if let (Some(from), Some(sha)) = (&move_from, &b.expected_sha) {
        if *from != slug {
            let del = delete_common(&ui, from, sha).await;
            return match del {
                Ok(()) => super::ui::ok(json!({ "slug": slug, "moved_from": from })),
                Err(text) => super::ui::ok(json!({
                    "slug": slug, "moved_from": from,
                    "warning": format!("created «{slug}», but deleting «{from}» failed: {text}"),
                })),
            };
        }
    }
    super::ui::ok(json!({ "slug": slug }))
}

async fn delete_common(
    ui: &super::ui::UiState,
    slug: &str,
    expected_sha: &str,
) -> Result<(), String> {
    let live = ui.wiki.list_docs("").await.unwrap_or_default();
    let verdict = delete_guard(slug, &live);
    if let Some(refusal) = verdict.refusal {
        return Err(match refusal {
            DeleteRefusal::RootPrefix(c) => format!("root-prefix: {}", c.join(", ")),
            DeleteRefusal::ParentCollision(par) => format!("parent-collision: {par}"),
        });
    }
    let usecase = DocsDeleteUseCase::new(ui.wiki.clone(), ui.blobs.clone());
    let request = DeleteRequest {
        slug: slug.to_string(),
        project: context_project(slug, ui),
        message: format!("delete: {slug}"),
        twins: verdict.twins.clone(),
        expected_sha: Some(expected_sha.to_string()),
    };
    usecase.delete(request).await.map(|_| ()).map_err(|e| e.to_string())
}

pub(crate) async fn delete_doc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    axum::Json(b): axum::Json<DeleteBody>,
) -> axum::response::Response {
    let ui = match gate_ui(&state, &headers) { Ok(u) => u, Err(r) => return r };
    let slug = sanitize_slug(&slug);
    if !allowed(&ui, &slug) {
        return super::ui::err(StatusCode::FORBIDDEN, "wiki slug outside Projects/Experience");
    }
    match delete_common(&ui, &slug, &b.expected_sha).await {
        Ok(()) => super::ui::ok(json!({ "slug": slug, "deleted": true })),
        Err(text) if text.contains("doc conflict") => {
            super::ui::err(StatusCode::CONFLICT, &text)
        }
        Err(text) => super::ui::err(StatusCode::UNPROCESSABLE_ENTITY, &text),
    }
}

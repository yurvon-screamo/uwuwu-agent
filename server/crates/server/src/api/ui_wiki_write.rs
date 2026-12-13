//! Запись/удаление вики-UI (#2414): общий путь с MCP, allowlist — `ui_wiki`.

use super::http::AppState;
use super::ui_wiki::{allowed, context_project, gate_ui, write_error};
use super::ui_wiki_save::prepare_save;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_usecase::docs_delete::{
    guard as delete_guard, DeleteRefusal, DeleteRequest, DocsDeleteUseCase,
};
use uwuwu_usecase::{jst_stamp, sanitize_slug, Clock, DocsWriteUseCase, WriteRequest};

#[derive(Debug, Deserialize)]
pub(crate) struct SaveBody {
    pub(crate) title: String,
    pub(crate) body: Option<String>,
    /// Нет поля — новый документ; есть (даже пустой) — sha открытого.
    pub(crate) expected_sha: Option<String>,
    /// Исходный слаг при перемещении сменой пути.
    pub(crate) move_from: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeleteBody {
    expected_sha: String,
}

fn now_stamp() -> String {
    jst_stamp(crate::clock::SystemClock.now_ms())
}

pub(crate) async fn save_doc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    axum::Json(b): axum::Json<SaveBody>,
) -> axum::response::Response {
    let ui = match gate_ui(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let now = now_stamp();
    let prepared = match prepare_save(&ui, &slug, &b, &now).await {
        Ok(p) => p,
        Err(r) => return *r,
    };
    let request = WriteRequest {
        slug: prepared.slug.clone(),
        content: prepared.content,
        message: format!("write: {}", prepared.slug),
        expected: prepared.expected,
    };
    let usecase = DocsWriteUseCase::new(ui.wiki.clone());
    if let Err(e) = usecase.write(request, &now).await {
        return write_error(&e);
    }
    // Перемещение: новый записан; старый сносится общим путём. Отказ — warning.
    if let (Some(from), Some(sha)) = (&prepared.move_from, &prepared.move_sha) {
        if *from != prepared.slug {
            return match delete_common(&ui, from, sha).await {
                Ok(()) => super::ui::ok(json!({ "slug": prepared.slug, "moved_from": from })),
                Err(text) => super::ui::ok(json!({
                    "slug": prepared.slug, "moved_from": from,
                    "warning": format!("created «{}», but deleting «{from}» failed: {text}", prepared.slug),
                })),
            };
        }
    }
    super::ui::ok(json!({ "slug": prepared.slug }))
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
    usecase
        .delete(request)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(crate) async fn delete_doc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    axum::Json(b): axum::Json<DeleteBody>,
) -> axum::response::Response {
    let ui = match gate_ui(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let slug = sanitize_slug(&slug);
    if !allowed(&ui, &slug) {
        return super::ui::err(
            StatusCode::FORBIDDEN,
            "wiki slug outside Projects/Experience",
        );
    }
    match delete_common(&ui, &slug, &b.expected_sha).await {
        Ok(()) => super::ui::ok(json!({ "slug": slug, "deleted": true })),
        Err(text) if text.contains("doc conflict") => super::ui::err(StatusCode::CONFLICT, &text),
        Err(text) => super::ui::err(StatusCode::UNPROCESSABLE_ENTITY, &text),
    }
}

#[cfg(test)]
#[path = "ui_wiki_write_tests.rs"]
mod ui_wiki_write_tests;

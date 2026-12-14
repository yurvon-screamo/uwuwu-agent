//! Публичная документация гостю (#2446): гайд встроен в бинарь, вики-стор не читается.

pub(crate) use super::public_docs_assets::ASSETS;
pub(crate) use super::public_docs_split::split_guide;
use super::public_docs_split::Guide;
use axum::{extract::Path, http::StatusCode, response::IntoResponse, routing::get, Router};
use serde_json::json;
use std::sync::{Arc, OnceLock};

const GUIDE: &str = include_str!("../../../../ui/tests/documentation/user-guide.md");

fn guide() -> &'static Guide {
    static GUIDE_SPLIT: OnceLock<Guide> = OnceLock::new();
    GUIDE_SPLIT.get_or_init(|| split_guide(GUIDE))
}

pub(crate) fn router() -> Router<Arc<super::http::AppState>> {
    Router::new()
        .route("/api/public/docs", get(list_public_docs))
        .route("/api/public/docs/assets/{name}", get(public_asset))
        .route("/api/public/docs/{*slug}", get(read_public_doc))
}

async fn list_public_docs() -> axum::response::Response {
    let g = guide();
    let docs: Vec<_> = g
        .articles
        .iter()
        .map(|a| json!({ "slug": a.slug, "title": a.title, "group": a.group }))
        .collect();
    super::ui::ok(json!({ "guide_title": g.title, "docs": docs }))
}

async fn read_public_doc(Path(slug): Path<String>) -> axum::response::Response {
    match guide().articles.iter().find(|a| a.slug == slug) {
        Some(a) => super::ui::ok(json!({ "slug": a.slug, "title": a.title, "body": a.body })),
        None => super::ui::err(StatusCode::NOT_FOUND, "doc not found"),
    }
}

async fn public_asset(Path(name): Path<String>) -> axum::response::Response {
    match ASSETS.iter().find(|(n, _)| *n == name) {
        Some((_, bytes)) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "image/png")],
            *bytes,
        )
            .into_response(),
        None => super::ui::err(StatusCode::NOT_FOUND, "doc not found"),
    }
}

#[cfg(test)]
#[path = "public_docs_tests.rs"]
pub(crate) mod tests;

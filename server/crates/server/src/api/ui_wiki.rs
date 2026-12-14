//! REST вики-UI (#2414): только `Projects/{известный проект}/*` и
//! `Experience/*`. Allowlist — на каждом эндпоинте до чтения стора
//! (403); запись и удаление идут общими путями `DocsWriteUseCase` /
//! `DocsDeleteUseCase` с MCP, гарды в единственном экземпляре.

use super::http::AppState;
use super::ui_wiki_fm::{doc_title, fm_value};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_usecase::{fm_guard, sanitize_slug, DocsWriteError};

#[derive(Debug, Deserialize)]
pub(crate) struct ListQuery {
    prefix: Option<String>,
}

pub(crate) fn known_project(ui: &super::ui::UiState, slug: &str) -> Option<String> {
    let rest = slug.strip_prefix("Projects/")?;
    let project = rest.split('/').next()?;
    ui.boards
        .iter()
        .map(|(p, _)| p.as_str())
        .find(|p| *p == project)
        .map(str::to_string)
}

/// Сегмент проекта для бэкапа/вложений из слага контекста.
pub(crate) fn context_project(slug: &str, ui: &super::ui::UiState) -> String {
    if slug == "Experience" || slug.starts_with("Experience/") {
        "Experience".to_string()
    } else {
        known_project(ui, slug).unwrap_or_else(|| "wiki".to_string())
    }
}

pub(crate) fn allowed(ui: &super::ui::UiState, slug: &str) -> bool {
    // Слаг уже санитизирован: сегменты непусты, хвосты без "/".
    if let Some(rest) = slug.strip_prefix("Experience/") {
        return !rest.is_empty();
    }
    if let Some(rest) = slug.strip_prefix("Projects/") {
        // Нужны сегменты: проект + минимум один сегмент имени.
        return known_project(ui, slug).is_some() && rest.contains('/');
    }
    false
}

fn allowed_prefix(ui: &super::ui::UiState, prefix: &str) -> bool {
    prefix == "Experience"
        || (prefix.starts_with("Projects/") && known_project(ui, &format!("{prefix}/x")).is_some())
}

pub(crate) fn gate_ui(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Arc<super::ui::UiState>, Box<axum::response::Response>> {
    if !super::ui::gate(state, headers) {
        return Err(Box::new(super::ui::err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        )));
    }
    super::ui::ui(state).ok_or_else(|| {
        Box::new(super::ui::err(
            StatusCode::NOT_FOUND,
            "ui unavailable in memory mode",
        ))
    })
}

pub(crate) async fn list_docs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> axum::response::Response {
    let ui = match gate_ui(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let prefix = sanitize_slug(q.prefix.as_deref().unwrap_or(""));
    if !allowed_prefix(&ui, &prefix) {
        return super::ui::err(
            StatusCode::FORBIDDEN,
            "wiki prefix outside Projects/Experience",
        );
    }
    match ui.wiki.list_docs(&prefix).await {
        Ok(docs) => {
            let docs: Vec<String> = docs
                .into_iter()
                .filter(|d| allowed(&ui, &sanitize_slug(d)))
                .collect();
            super::ui::ok(json!({ "prefix": prefix, "docs": docs }))
        }
        Err(e) => super::ui::err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// Формат «даты обновления» документа для UI: DD.MM HH:MM в
/// фиксированном смещении UTC+9 (S9 #2508). RFC3339 со смещением
/// пересчитывается в UTC+9; наивные значения трактуются как UTC.
/// Пустое/непарсимое — без изменений (UI показывает как есть).
pub(crate) fn format_updated_ru(raw: &str) -> String {
    use chrono::TimeZone;
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let plus9 = chrono::FixedOffset::east_opt(9 * 3600).expect("UTC+9 offset");
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return dt.with_timezone(&plus9).format("%d.%m %H:%M").to_string();
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw, fmt) {
            let utc = chrono::Utc.from_utc_datetime(&naive);
            return utc.with_timezone(&plus9).format("%d.%m %H:%M").to_string();
        }
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return date.format("%d.%m").to_string();
    }
    raw.to_string()
}

pub(crate) async fn read_doc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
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
    match ui.wiki.read_doc_snapshot(&slug).await {
        Ok(Some(snap)) => {
            let (fm, body) = match fm_guard::split(&snap.content) {
                Some((f, b)) => (Some(f.to_string()), b.trim_start_matches('\n').to_string()),
                None => (None, snap.content.clone()),
            };
            let updated_raw = fm
                .as_deref()
                .and_then(|f| fm_value(f, "lastmod").or_else(|| fm_value(f, "date")))
                .unwrap_or_default();
            // Дата документа рождается здесь в фиксированном UTC+9
            // («DD.MM HH:MM», S9 #2508): снимок UI одинаков в любой
            // зоне машины; непарсимое значение — как есть.
            let updated = format_updated_ru(&updated_raw);
            let title = doc_title(fm.as_deref(), &body, &slug);
            super::ui::ok(json!({
                "slug": slug, "title": title, "updated": updated,
                "body": body, "blob_sha": snap.blob_sha,
            }))
        }
        Ok(None) => super::ui::err(StatusCode::NOT_FOUND, "doc not found"),
        Err(e) => super::ui::err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub(crate) fn write_error(e: &DocsWriteError) -> axum::response::Response {
    match e {
        DocsWriteError::Conflict { slug } => super::ui::err(
            StatusCode::CONFLICT,
            &format!("doc «{slug}» изменился с момента открытия; перечитайте и повторите"),
        ),
        DocsWriteError::EmptySlug => {
            super::ui::err(StatusCode::UNPROCESSABLE_ENTITY, "slug is required")
        }
        DocsWriteError::JournalRefused(t) | DocsWriteError::ReadFailed(t) => {
            super::ui::err(StatusCode::UNPROCESSABLE_ENTITY, t)
        }
        DocsWriteError::RootPrefix { slug, .. } => super::ui::err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("refused: root-prefix — «{slug}» outside the wiki structure"),
        ),
        DocsWriteError::ParentCollision { parent } => super::ui::err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("refused: parent-collision — «{parent}» is a live doc (file, not a folder)"),
        ),
        DocsWriteError::SuffixCollision { slug, candidates } => super::ui::err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!(
                "refused: suffix-collision — «{slug}» collides with: {}",
                candidates.join(", ")
            ),
        ),
        DocsWriteError::Wiki(e) => match e {
            uwuwu_usecase::UsecaseError::RaceRef(r) => super::ui::err(
                StatusCode::CONFLICT,
                &format!("refused: race-ref — {r}; перечитайте документ"),
            ),
            other => super::ui::err(StatusCode::BAD_REQUEST, &other.to_string()),
        },
    }
}

#[cfg(test)]
#[path = "ui_wiki_tests.rs"]
pub(crate) mod ui_wiki_tests;

//! Подготовка сохранения вики-UI (#2414): allowlist, заголовок,
//! семантика перемещения и сборка fm через `fm_guard::with_title`.

use super::ui_wiki::allowed;
use super::ui_wiki_write::SaveBody;
use axum::http::StatusCode;
use uwuwu_usecase::{fm_guard, sanitize_slug, ExpectedSha, WikiRepo};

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
) -> Result<String, Box<axum::response::Response>> {
    let existing = match source_slug {
        Some(s) => match wiki.read_doc_snapshot(s).await {
            Ok(snap) => snap.map(|x| x.content),
            Err(e) => {
                return Err(Box::new(super::ui::err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &e.to_string(),
                )))
            }
        },
        None => None,
    };
    Ok(fm_guard::with_title(existing.as_deref(), title, body, now))
}

/// Подготовленное сохранение: целевой слаг, собранный документ,
/// ожидаемое состояние и исходник при перемещении.
pub(crate) struct PreparedSave {
    pub(crate) slug: String,
    pub(crate) content: String,
    pub(crate) expected: ExpectedSha,
    pub(crate) move_from: Option<String>,
    pub(crate) move_sha: Option<String>,
}

pub(crate) async fn prepare_save(
    ui: &super::ui::UiState,
    slug: &str,
    b: &SaveBody,
    now: &str,
) -> Result<PreparedSave, Box<axum::response::Response>> {
    let forbidden = || {
        super::ui::err(
            StatusCode::FORBIDDEN,
            "wiki slug outside Projects/Experience",
        )
    };
    let slug = sanitize_slug(slug);
    if !allowed(ui, &slug) {
        return Err(Box::new(forbidden()));
    }
    if b.title.trim().is_empty() {
        return Err(Box::new(super::ui::err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "title is required",
        )));
    }
    let body = b.body.clone().unwrap_or_default();
    let move_from = b
        .move_from
        .as_deref()
        .map(sanitize_slug)
        .filter(|s| !s.is_empty());
    let is_move = move_from.as_deref().is_some_and(|f| f != slug);
    if is_move && !allowed(ui, move_from.as_deref().expect("is_move")) {
        return Err(Box::new(forbidden()));
    }
    // Перемещение без sha источника молча стало бы копией: снос
    // старого документа некому сверить (ревью Low-2) — отказ до записи.
    if is_move && b.expected_sha.is_none() {
        return Err(Box::new(super::ui::err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "move_from requires expected_sha of the source document",
        )));
    }
    // Перемещение: цель Absent, fm — от исходника; правка: Sha, fm — свой.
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
    let content = assemble(ui.wiki.as_ref(), source.as_deref(), &b.title, &body, now).await?;
    Ok(PreparedSave {
        slug,
        content,
        expected,
        move_from,
        move_sha: b.expected_sha.clone(),
    })
}

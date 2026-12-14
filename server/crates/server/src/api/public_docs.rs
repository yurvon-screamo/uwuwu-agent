//! Публичная документация гостю (#2446): юзер-гайд из репозитория
//! встроен в бинарь; вики-стор контур не читает, состояния не требует.

use super::public_docs_assets::ASSETS;
use axum::{extract::Path, http::StatusCode, response::IntoResponse, routing::get, Router};
use serde_json::json;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

const GUIDE: &str = include_str!("../../../../ui/tests/documentation/user-guide.md");

/// Одна статья гайда: слаг `<группа>/<статья>`, тело — markdown раздела.
struct Article {
    slug: String,
    title: String,
    group: String,
    body: String,
}

/// Нарезанный гайд: заголовок справочника и статьи в порядке файла.
struct Guide {
    title: String,
    articles: Vec<Article>,
}

/// Сегмент слага: нижний регистр, прогон не-буквенно-цифровых — `-`
/// (`#2446`); пустой результат даёт `statya`.
fn slug_segment(title: &str) -> String {
    let mut seg = String::new();
    for ch in title.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            seg.push(ch);
        } else if !seg.is_empty() && !seg.ends_with('-') {
            seg.push('-');
        }
    }
    let seg = seg.trim_matches('-');
    if seg.is_empty() {
        "statya".to_string()
    } else {
        seg.to_string()
    }
}

/// Перепись медиа одной строки: известная картинка — публичный URL,
/// неизвестная — подпись `*alt*` (пустой alt удаляется) (#2446).
fn rewrite_line_images(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(open) = rest.find("![") {
        let after_alt = &rest[open + 2..];
        let Some(alt_end) = after_alt.find("](") else {
            break;
        };
        let dest = &after_alt[alt_end + 2..];
        let Some(close) = dest.find(')') else { break };
        let alt = &after_alt[..alt_end];
        let url = dest[..close].split_whitespace().next().unwrap_or("");
        let name = url.rsplit('/').next().unwrap_or("");
        out.push_str(&rest[..open]);
        if ASSETS.iter().any(|(n, _)| *n == name) {
            out.push_str(&format!("![{alt}](/api/public/docs/assets/{name})"));
        } else if !alt.trim().is_empty() {
            out.push_str(&format!("*{alt}*"));
        }
        rest = &dest[close + 1..];
    }
    out.push_str(rest);
}

/// Перепись медиа всего тела; внутри ограждённых блоков — как есть.
fn rewrite_images(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut in_fence = false;
    for (i, line) in body.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            out.push_str(line);
        } else if in_fence {
            out.push_str(line);
        } else {
            rewrite_line_images(line, &mut out);
        }
    }
    out
}

/// Нарезка: H1 — заголовок, `##` — группа, `###` — статья; преамбула
/// группы — в первой статье, заголовки в fence нарезку не режут.
fn split_guide(text: &str) -> Guide {
    let mut guide = Guide {
        title: String::new(),
        articles: Vec::new(),
    };
    let mut bodies: Vec<Vec<String>> = Vec::new();
    let mut group = String::new();
    let mut group_seg = String::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut preamble: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut current: Option<usize> = None;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```");
        if !in_fence && !fence {
            if let Some(h1) = line.strip_prefix("# ") {
                if guide.title.is_empty() {
                    guide.title = h1.trim().to_string();
                }
                continue;
            }
            if let Some(h2) = line.strip_prefix("## ") {
                group = h2.trim().to_string();
                group_seg = slug_segment(&group);
                seen.clear();
                preamble.clear();
                current = None;
                continue;
            }
            if let Some(h3) = line.strip_prefix("### ") {
                let title = h3.trim().to_string();
                let base = slug_segment(&title);
                let mut seg = base.clone();
                let mut n = 2;
                while seen.contains(&seg) {
                    seg = format!("{base}-{n}");
                    n += 1;
                }
                seen.insert(seg.clone());
                guide.articles.push(Article {
                    slug: format!("{group_seg}/{seg}"),
                    title,
                    group: group.clone(),
                    body: String::new(),
                });
                bodies.push(std::mem::take(&mut preamble));
                current = Some(guide.articles.len() - 1);
                continue;
            }
        }
        if fence {
            in_fence = !in_fence;
        }
        match current {
            Some(i) => bodies[i].push(line.to_string()),
            None if !group.is_empty() => preamble.push(line.to_string()),
            None => {}
        }
    }
    for (article, lines) in guide.articles.iter_mut().zip(bodies) {
        article.body = rewrite_images(lines.join("\n").trim_matches('\n'));
    }
    guide
}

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

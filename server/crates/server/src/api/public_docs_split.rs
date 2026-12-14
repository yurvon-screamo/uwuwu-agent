//! Нарезка публичного гайда на статьи (#2446): чистые функции поверх
//! встроенного текста; заголовки внутри ограждённых блоков не режут.

use super::public_docs_assets::ASSETS;
use std::collections::{HashMap, HashSet};

pub(crate) struct Article {
    pub(crate) slug: String,
    pub(crate) title: String,
    pub(crate) group: String,
    pub(crate) body: String,
}

pub(crate) struct Guide {
    pub(crate) title: String,
    pub(crate) articles: Vec<Article>,
}

/// Сегмент слага (#2446): прогон не-буквенно-цифровых — `-`; пустой — `statya`.
pub(crate) fn slug_segment(title: &str) -> String {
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

/// Перепись медиа строки (#2446): известная — публичный URL, неизвестная — `*alt*`.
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

/// Уникальный сегмент статьи внутри группы: дубль получает `-2`, `-3`.
fn unique_segment(seen: &mut HashSet<String>, title: &str) -> String {
    let base = slug_segment(title);
    let mut seg = base.clone();
    let mut n = 2;
    while seen.contains(&seg) {
        seg = format!("{base}-{n}");
        n += 1;
    }
    seen.insert(seg.clone());
    seg
}

enum Head<'a> {
    H1(&'a str),
    H2(&'a str),
    H3(&'a str),
    Text,
}

fn classify(line: &str) -> Head<'_> {
    if let Some(t) = line.strip_prefix("### ") {
        Head::H3(t.trim())
    } else if let Some(t) = line.strip_prefix("## ") {
        Head::H2(t.trim())
    } else if let Some(t) = line.strip_prefix("# ") {
        Head::H1(t.trim())
    } else {
        Head::Text
    }
}

/// Сегмент группы: статический `assets` маршрута ассетов выигрывает
/// у wildcard `{*slug}`, поэтому группе Assets даётся суффикс (#2446 Low).
fn group_segment(title: &str) -> String {
    let seg = slug_segment(title);
    if seg == "assets" {
        "assets-2".to_string()
    } else {
        seg
    }
}

/// Строка тела: в текущую статью, иначе в преамбулу группы.
fn push_line(
    current: Option<usize>,
    bodies: &mut [Vec<String>],
    preamble: &mut Vec<String>,
    group: &str,
    line: &str,
) {
    match current {
        Some(i) => bodies[i].push(line.to_string()),
        None if !group.is_empty() => preamble.push(line.to_string()),
        None => {}
    }
}

/// Нарезка: H1 — заголовок, `##` — группа, `###` — статья; преамбула
/// группы — в первой статье, заголовки в fence нарезку не режут.
pub(crate) fn split_guide(text: &str) -> Guide {
    let mut guide = Guide {
        title: String::new(),
        articles: Vec::new(),
    };
    let mut bodies: Vec<Vec<String>> = Vec::new();
    let mut group = String::new();
    let mut group_seg = String::new();
    let mut seen: HashMap<String, HashSet<String>> = HashMap::new();
    let mut preamble: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut current: Option<usize> = None;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```");
        let heading_ok = !in_fence && !fence;
        if fence {
            in_fence = !in_fence;
        }
        if heading_ok {
            match classify(line) {
                Head::H1(t) => {
                    if guide.title.is_empty() {
                        guide.title = t.to_string();
                    }
                    continue;
                }
                Head::H2(t) => {
                    group = t.to_string();
                    group_seg = group_segment(&group);
                    preamble.clear();
                    current = None;
                    continue;
                }
                Head::H3(t) => {
                    let seg = unique_segment(seen.entry(group_seg.clone()).or_default(), t);
                    guide.articles.push(Article {
                        slug: format!("{group_seg}/{seg}"),
                        title: t.to_string(),
                        group: group.clone(),
                        body: String::new(),
                    });
                    bodies.push(std::mem::take(&mut preamble));
                    current = Some(guide.articles.len() - 1);
                    continue;
                }
                Head::Text => {}
            }
        }
        push_line(current, &mut bodies, &mut preamble, &group, line);
    }
    for (article, lines) in guide.articles.iter_mut().zip(bodies) {
        article.body = rewrite_images(lines.join("\n").trim_matches('\n'));
    }
    guide
}

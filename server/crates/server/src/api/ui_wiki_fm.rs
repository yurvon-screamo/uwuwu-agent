//! Парсинг fm-шапки вики-документа для DTO чтения (#2414):
//! title/lastmod верхней строкой блока, без YAML-зависимости.

/// Значение fm-поля верхней строки блока (без отступа), с распаковкой
/// двойных кавычек канонической сериализации.
pub(crate) fn fm_value(fm: &str, key: &str) -> Option<String> {
    for line in fm.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let v = v.trim();
        if let Some(inner) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            return Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"));
        }
        return Some(v.to_string());
    }
    None
}

pub(crate) fn doc_title(fm: Option<&str>, body: &str, slug: &str) -> String {
    if let Some(t) = fm
        .and_then(|b| fm_value(b, "title"))
        .filter(|t| !t.trim().is_empty())
    {
        return t;
    }
    for line in body.lines() {
        if let Some(h) = line.strip_prefix("# ") {
            if !h.trim().is_empty() {
                return h.trim().to_string();
            }
        }
    }
    slug.rsplit('/').next().unwrap_or(slug).to_string()
}

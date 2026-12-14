//! Производные вложения тела документа (#2414): markdown-ссылки
//! вне кода — список блока «Вложения» и снятие ссылки.

/// Вложение, выведенное из markdown-ссылки тела.
pub struct DerivedAttach {
    pub name: String,
    pub url: String,
    /// Точный текст ссылки/картинки в теле — для снятия вложения.
    pub snippet: String,
    pub image: bool,
}

/// Снятие вложения в черновике: вырезает его ссылку из тела.
pub fn strip_snippet(body: &str, snippet: &str) -> String {
    let with_nl = format!("{snippet}\n");
    if let Some(pos) = body.find(&with_nl) {
        let mut out = body.to_string();
        out.replace_range(pos..pos + with_nl.len(), "");
        out
    } else if let Some(pos) = body.find(snippet) {
        let mut out = body.to_string();
        out.replace_range(pos..pos + snippet.len(), "");
        out
    } else {
        body.to_string()
    }
}

/// Производные вложения тела: markdown-ссылки и картинки вне
/// fenced-блоков и inline-кода (ссылки в коде — не вложения, Low-2
/// плана: семантика закреплена здесь и тестами).
pub fn derived_attachments(body: &str) -> Vec<DerivedAttach> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in body.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        scan_line_links(line, &mut out);
    }
    out
}

fn scan_line_links(line: &str, out: &mut Vec<DerivedAttach>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_code = false;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if in_code {
            i += 1;
            continue;
        }
        match link_at(line, i) {
            Some((att, next)) => {
                i = next;
                out.push(att);
            }
            None => i += 1,
        }
    }
}

/// Ссылка/картинка с позиции `i` (открывающий `[` или `![`): пара
/// (вложение, индекс за закрывающей скобкой).
fn link_at(line: &str, i: usize) -> Option<(DerivedAttach, usize)> {
    let bytes = line.as_bytes();
    let image = bytes[i] == b'!' && line[i + 1..].starts_with('[');
    if bytes[i] != b'[' && !image {
        return None;
    }
    let open = if image { i + 1 } else { i };
    let att = parse_link(line, open, image)?;
    Some((att, att_end(line, open)))
}

fn parse_link(line: &str, open: usize, image: bool) -> Option<DerivedAttach> {
    let rest = &line[open + 1..];
    let close = rest.find("](")?;
    let alt = &rest[..close];
    let url_start = open + 1 + close + 2;
    let url_end = line[url_start..].find(')')? + url_start;
    let url = line[url_start..url_end].trim();
    if url.is_empty() {
        return None;
    }
    let name = if alt.trim().is_empty() {
        url.split(['?', '#'])
            .next()
            .unwrap_or(url)
            .rsplit('/')
            .next()
            .unwrap_or(url)
            .to_string()
    } else {
        alt.to_string()
    };
    // Картинка против файла — по расширению классификатором вложений
    // (ревью Low-3); синтаксический «!» параметра нужен только сниппету.
    let is_image = crate::attach::is_image_filename(&name);
    Some(DerivedAttach {
        name,
        url: url.to_string(),
        snippet: line[if image { open - 1 } else { open }..=url_end].to_string(),
        image: is_image,
    })
}

fn att_end(line: &str, open: usize) -> usize {
    let url_start = open + 1 + line[open + 1..].find("](").expect("link") + 2;
    line[url_start..].find(')').expect("link") + url_start + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_skips_code_and_fences() {
        let body = "# T\n\n![shot.png](https://x/1.png)\n\n`[code](https://x/2)`\n\n```\n[fenced](https://x/3)\n```\n\n[отчёт](https://x/4.pdf)\n";
        let atts = derived_attachments(body);
        let names: Vec<&str> = atts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["shot.png", "отчёт"], "{names:?}");
        assert!(atts[0].image && !atts[1].image);
        assert_eq!(atts[0].snippet, "![shot.png](https://x/1.png)");
    }

    #[test]
    fn strip_snippet_removes_link_only() {
        let body = "a\n\n![x.png](u)\nb\n";
        assert_eq!(strip_snippet(body, "![x.png](u)"), "a\n\nb\n");
        assert_eq!(strip_snippet(body, "нет"), body);
    }
}

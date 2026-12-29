//! Дословная выборка фенсов вики-дока (uwuwu#3003, NFT-1): тело каждого
//! фенса с нужным языком попадает в файл байт-в-байт из ответа сервера —
//! модель текст не перепечатывает. Чистая нарезка; запись на диск —
//! серверный тул `docs_export_fences`.

/// Один извлечённый фенс: имя файла без расширения и тело.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    pub name: String,
    pub body: String,
}

/// Фенсы `md` с info-строкой, чей первый токен равен `lang` (без учёта
/// регистра). Тело — строки между открывающей и закрывающей линиями,
/// каждая с `\n`, `\r` сохраняется (байт-в-байт). Незакрытый фенс
/// читается до конца дока как обычный. Имя файла: первый идентификатор
/// тела (лексема `[A-Za-z0-9_-]+` в начале строки, до 40 знаков,
/// начинается с буквы) — `specification {` даёт `specification`; при
/// повторе — `<идентификатор>-<n>` с двойки, при отсутствии —
/// `fence-<номер с единицы>`.
pub fn extract_fences(md: &str, lang: &str) -> Vec<Fence> {
    let mut out: Vec<Fence> = Vec::new();
    let mut body: Option<Vec<&str>> = None;
    for line in md.split('\n') {
        let t = line.trim_start();
        if let Some(info) = t.strip_prefix("```") {
            match body.take() {
                Some(lines) => out.push(Fence {
                    name: String::new(),
                    body: lines.join("\n") + "\n",
                }),
                None => {
                    let is_lang = info
                        .split_whitespace()
                        .next()
                        .is_some_and(|tok| tok.eq_ignore_ascii_case(lang));
                    if is_lang {
                        body = Some(Vec::new());
                    } else {
                        body = None;
                    }
                }
            }
            continue;
        }
        if let Some(lines) = body.as_mut() {
            lines.push(line);
        }
    }
    if let Some(lines) = body {
        // Незакрытый фенс: тело до конца дока.
        out.push(Fence {
            name: String::new(),
            body: lines.join("\n") + "\n",
        });
    }
    let mut names: Vec<String> = Vec::with_capacity(out.len());
    for (i, f) in out.iter().enumerate() {
        names.push(fence_name(f, i, &names));
    }
    for (f, name) in out.iter_mut().zip(names) {
        f.name = name;
    }
    out
}

/// Имя одного фенса: идентификатор тела, при повторе — с номером.
fn fence_name(f: &Fence, i: usize, names: &[String]) -> String {
    {
        let stem = f
            .body
            .lines()
            .find_map(first_identifier)
            .unwrap_or_else(|| format!("fence-{}", i + 1));
        let mut name = stem.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{stem}-{n}");
            n += 1;
        }
        name
    }
}

/// Первый идентификатор строки: непустая лексема `[A-Za-z0-9_-]`,
/// начинающаяся буквой, до 40 знаков; лексема длиннее — не имя.
fn first_identifier(line: &str) -> Option<String> {
    let t = line.trim_start();
    let tok: String = t
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    (tok.starts_with(|c: char| c.is_ascii_alphabetic()) && tok.len() <= 40).then_some(tok)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "---\ntitle: t\n---\n\n# M\n\n```c4\nspecification {\n  a\n}\n```\n\ntext\n\n```c4\nmodel {\n}\n```\n\n```toml\nx = 1\n```\n\n```C4\nviews {\n}\n```\n";

    #[test]
    fn lang_fences_only_and_bodies_verbatim() {
        let f = extract_fences(DOC, "c4");
        assert_eq!(
            f.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["specification", "model", "views"]
        );
        assert_eq!(f[0].body, "specification {\n  a\n}\n");
        assert_eq!(f[2].body, "views {\n}\n");
    }

    #[test]
    fn no_lang_fence_is_empty_not_error() {
        assert!(extract_fences(DOC, "rust").is_empty());
        assert!(extract_fences("", "c4").is_empty());
    }

    #[test]
    fn duplicate_or_missing_stem_falls_back_to_ordinal() {
        let md = "```c4\nmodel {\n```\n```c4\nmodel {\n```\n```c4\n# комментарий\n```\n```c4\n123abc\n```\n";
        let names: Vec<_> = extract_fences(md, "c4")
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["model", "model-2", "fence-3", "fence-4"]);
    }

    #[test]
    fn crlf_body_is_kept_byte_for_byte() {
        let md = "---\r\ntitle: t\r\n---\r\n\r\n```c4\r\nmodel {\r\n}\r\n```\r\n";
        let f = extract_fences(md, "c4");
        assert_eq!(f[0].body, "model {\r\n}\r\n");
    }

    #[test]
    fn fm_and_indented_fences() {
        let md = "---\n```c4\nin-fm\n```\n---\n\n  ```c4\n  indented {\n  ```\n";
        let f = extract_fences(md, "c4");
        assert_eq!(f.len(), 2, "фенс внутри fm считается обычным фенсом");
        assert_eq!(f[1].body, "  indented {\n");
    }
}

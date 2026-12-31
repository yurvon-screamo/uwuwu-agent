//! Компакт-проекция экспорта сессии (#2270, п. 3; uwuwu#2977).
//! reasoning выбрасывается, выводы инструментов и длинные строковые
//! аргументы урезаются с пометкой, тела файлов и inline-картинок (data URL)
//! заменяются меткой размера; info, роли, тексты пользователя/ассистента
//! и имена инструментов сохраняются. Не-JSON экспорт отдаётся как есть —
//! проекции нечего разбирать, молчаливой потери нет.

use serde_json::Value;

const COMPACT_LIMIT_CHARS: usize = 2000;

pub(super) fn compact_export(export: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(export) else {
        return export.to_string();
    };
    if value.get("messages").is_some() {
        if let Some(messages) = value.get_mut("messages") {
            *messages = compact_value(messages, Site::default());
        }
    }
    value.to_string()
}

/// Место значения в дампе: от него зависит, какое правило применяется.
#[derive(Clone, Copy, Default)]
struct Site {
    /// Внутри аргументов инструмента (`input`/`args`/`arguments`).
    in_args: bool,
    /// Внутри `state` tool-парта или `files`/`source` сообщения: элемент
    /// `type: "text"` здесь — вывод инструмента, а не текст сообщения.
    payload: bool,
}

/// Рекурсивная проекция одного значения.
fn compact_value(value: &Value, site: Site) -> Value {
    match value {
        Value::Object(map) => {
            if is_reasoning(map) {
                return Value::Null;
            }
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, val) in map {
                if key == "reasoningEncryptedContent" {
                    continue;
                }
                let projected = match (key.as_str(), val) {
                    ("output", _) => compact_tool_output(val),
                    ("content", _) if type_is(map, "tool") => compact_value(
                        val,
                        Site {
                            payload: true,
                            ..site
                        },
                    ),
                    (_, Value::String(s)) => compact_string(s, site, map),
                    (_, _) => {
                        let next = Site {
                            in_args: site.in_args
                                || matches!(key.as_str(), "input" | "args" | "arguments"),
                            payload: site.payload || is_payload_key(map, key),
                        };
                        compact_value(val, next)
                    }
                };
                out.insert(key.clone(), projected);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|item| item.get("type").and_then(Value::as_str) != Some("reasoning"))
                .map(|item| compact_value(item, site))
                .collect(),
        ),
        Value::String(s) => compact_string(s, site, &serde_json::Map::new()),
        other => other.clone(),
    }
}

fn is_reasoning(map: &serde_json::Map<String, Value>) -> bool {
    type_is(map, "reasoning")
}

fn type_is(map: &serde_json::Map<String, Value>, expected: &str) -> bool {
    map.get("type").and_then(Value::as_str) == Some(expected)
}

/// `state` у tool-парта и `files`/`source` у сообщения — контейнеры
/// двоичной полезной нагрузки и выводов инструмента.
fn is_payload_key(map: &serde_json::Map<String, Value>, key: &str) -> bool {
    match key {
        "state" => type_is(map, "tool"),
        "files" | "source" => true,
        _ => false,
    }
}

/// Строка значения: текст сообщения дословно; вывод инструмента
/// (`type: "text"` внутри полезной нагрузки) урезается; data URL вне
/// текстов сообщений заменяется меткой размера; аргументы урезаются.
fn compact_string(s: &str, site: Site, owner: &serde_json::Map<String, Value>) -> Value {
    let message_text = type_is(owner, "text") && !site.payload;
    if !message_text && s.starts_with("data:") {
        return Value::String(omitted_marker(s, owner));
    }
    if (type_is(owner, "text") && site.payload) || site.in_args {
        return Value::String(truncate_chars(s, COMPACT_LIMIT_CHARS));
    }
    Value::String(s.to_string())
}

/// Вывод инструмента: строка длиннее лимита урезается с пометкой;
/// прочее содержимое (объекты/массивы) проходит общую проекцию.
fn compact_tool_output(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(truncate_chars(s, COMPACT_LIMIT_CHARS)),
        other => compact_value(other, Site::default()),
    }
}

/// Метка вместо тела: `[omitted in compact: <mime> <name>, <bytes> bytes]`.
/// mime — из полей элемента (`mime`, `mediaType`) или заголовка data URL,
/// name — из `name`/`filename`, размер base64-тела считается арифметически,
/// без декодирования; не-base64 тело — длина в байтах.
fn omitted_marker(data_url: &str, owner: &serde_json::Map<String, Value>) -> String {
    let field = |names: &[&str]| {
        names.iter().find_map(|n| {
            owner
                .get(*n)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        })
    };
    let (header, body) = data_url
        .strip_prefix("data:")
        .map(|rest| rest.split_once(',').unwrap_or((rest, "")))
        .unwrap_or(("", ""));
    let url_mime = header.split(';').next().filter(|m| !m.is_empty());
    let mime = field(&["mime", "mediaType"])
        .or_else(|| url_mime.map(str::to_string))
        .unwrap_or_default();
    let name = field(&["name", "filename"]).unwrap_or_default();
    let bytes = if header.contains("base64") {
        body.len() * 3 / 4 - body.bytes().filter(|b| *b == b'=').count()
    } else {
        body.len()
    };
    format!("[omitted in compact: {mime} {name}, {bytes} bytes]")
}

/// Первые `limit` знаков + хвостовая пометка с полным размером;
/// короткая строка возвращается дословно.
fn truncate_chars(s: &str, limit: usize) -> String {
    let total = s.chars().count();
    if total <= limit {
        return s.to_string();
    }
    let head: String = s.chars().take(limit).collect();
    format!("{head}[truncated: showing {limit} of {total} chars]")
}

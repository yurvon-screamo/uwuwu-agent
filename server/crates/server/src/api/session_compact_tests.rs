use serde_json::{json, Value};

use super::session_compact::compact_export;

fn compact(messages: Value) -> Value {
    let dump = json!({ "info": { "id": "ses_x" }, "messages": messages }).to_string();
    serde_json::from_str(&compact_export(&dump)).expect("компакт — JSON")
}

fn part_message(role: &str, parts: Value) -> Value {
    json!({ "info": { "role": role }, "parts": parts })
}

/// Форма opencode v2: вывод tool-парта лежит в `state.content[].text`.
fn v2_tool_message(output: &str) -> Value {
    part_message(
        "assistant",
        json!([{ "type": "tool", "tool": "shell", "state": {
            "status": "completed",
            "input": { "command": "ls" },
            "content": [{ "type": "text", "text": output }]
        }}]),
    )
}

#[test]
fn compact_truncates_v2_tool_output_content() {
    let long_out = "y".repeat(2500);
    let out = compact(json!([v2_tool_message(&long_out)]));
    let text = &out["messages"][0]["parts"][0]["state"]["content"][0]["text"];
    assert_eq!(
        text,
        &json!(format!(
            "{}[truncated: showing 2000 of 2500 chars]",
            "y".repeat(2000)
        ))
    );
    assert_eq!(out["messages"][0]["parts"][0]["tool"], "shell");
}

/// Рекомендация план-ревью: внутри tool-парта действует правило data URL,
/// а не урезание.
#[test]
fn compact_replaces_data_url_inside_tool_content() {
    let out = compact(json!([part_message(
        "assistant",
        json!([{ "type": "tool", "tool": "read", "state": {
            "content": [{ "type": "text", "text": "data:image/png;base64,iVBORw0KGgo=" }]
        }}]),
    )]));
    assert_eq!(
        out["messages"][0]["parts"][0]["state"]["content"][0]["text"],
        "[omitted in compact: image/png , 8 bytes]"
    );
}

/// Регресс ревью: строковое значение под ключом `input`/`args`/`arguments`
/// урезается, как на master.
#[test]
fn compact_truncates_string_tool_argument() {
    let out = compact(json!([part_message(
        "assistant",
        json!([{ "type": "tool", "tool": "bash", "state": {
            "input": "x".repeat(3000), "args": "a".repeat(2500), "arguments": "b".repeat(100)
        }}])
    ),]));
    let state = &out["messages"][0]["parts"][0]["state"];
    assert_eq!(
        state["input"],
        json!(format!(
            "{}[truncated: showing 2000 of 3000 chars]",
            "x".repeat(2000)
        ))
    );
    assert_eq!(
        state["args"],
        json!(format!(
            "{}[truncated: showing 2000 of 2500 chars]",
            "a".repeat(2000)
        ))
    );
    assert_eq!(state["arguments"], "b".repeat(100));
}

/// Пин дескриптора: контракт компакта назван на поверхности тула.
#[test]
fn descriptor_names_compact_contract() {
    let list = crate::api::tools::tool_descriptors();
    let desc = list
        .as_array()
        .expect("список дескрипторов")
        .iter()
        .find(|t| t["name"] == "session_export")
        .expect("session_export")["inputSchema"]["properties"]["compact"]["description"]
        .as_str()
        .expect("описание compact");
    for phrase in [
        "state.output and state.content[] text",
        "[truncated: showing 2000 of <N> chars] marker",
        "[omitted in compact: <mime> <name>, <bytes> bytes] marker",
        "the full dump verbatim",
    ] {
        assert!(desc.contains(phrase), "{phrase} нет в: {desc}");
    }
}

#[test]
fn compact_replaces_file_data_url_with_marker() {
    // 12 знаков base64 с одним «=» = 8 байт.
    let data = "data:image/png;base64,iVBORw0KGgo=";
    let out = compact(json!([part_message(
        "user",
        json!([{ "type": "text", "text": "смотри", "files": [
            { "mime": "image/png", "name": "shot.png", "data": data }
        ]}])
    )]));
    let file = &out["messages"][0]["parts"][0]["files"][0];
    assert_eq!(
        file["data"],
        "[omitted in compact: image/png shot.png, 8 bytes]"
    );
    assert_eq!(file["mime"], "image/png");
    assert_eq!(file["name"], "shot.png");
    assert!(!out.to_string().contains("base64,"), "{out}");
}

#[test]
fn compact_replaces_inline_image_source() {
    let out = compact(json!([part_message(
        "user",
        json!([{ "type": "text", "text": "смотри", "source": {
            "type": "inline", "mime": "image/jpeg", "data": "data:image/jpeg;base64,iVBORw0KGgo="
        }}])
    )]));
    let source = &out["messages"][0]["parts"][0]["source"];
    assert_eq!(source["type"], "inline");
    assert_eq!(source["data"], "[omitted in compact: image/jpeg , 8 bytes]");
}

#[test]
fn compact_keeps_message_texts_verbatim() {
    let long_text = "т".repeat(2500);
    let out = compact(json!([
        part_message("user", json!([{ "type": "text", "text": long_text }])),
        part_message(
            "assistant",
            json!([{ "type": "text", "text": "data:text/plain,привет" }]),
        ),
    ]));
    assert_eq!(out["messages"][0]["parts"][0]["text"], json!(long_text));
    assert_eq!(
        out["messages"][1]["parts"][0]["text"],
        "data:text/plain,привет"
    );
}

#[test]
fn full_export_untouched() {
    // Полный режим не проходит через проекцию: компакт-функция не вызывается.
    // Здесь пин только того, что не-JSON экспорт отдаётся как есть.
    let raw = "not json at all";
    assert_eq!(compact_export(raw), raw);
}

/// Живой прогон (uwuwu#2977): полный дамп производственной сессии из
/// `UWUWU_COMPACT_LIVE_DUMP` прогоняется через новую проекцию. Агрегаты
/// без содержимого — в отчёт. Файл в репозиторий не коммитится.
#[test]
#[ignore = "нужен полный дамп: UWUWU_COMPACT_LIVE_DUMP=<path>"]
fn live_dump_projection_aggregates() {
    let Ok(path) = std::env::var("UWUWU_COMPACT_LIVE_DUMP") else {
        panic!("UWUWU_COMPACT_LIVE_DUMP не задан")
    };
    let full = std::fs::read_to_string(&path).expect("прочитать дамп");
    let compact = compact_export(&full);
    let full_json: Value = serde_json::from_str(&full).expect("полный дамп — JSON");
    let compact_json: Value = serde_json::from_str(&compact).expect("компакт — JSON");

    let texts = |v: &Value| -> Vec<String> {
        v["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["parts"].is_array())
            .flat_map(|m| m["parts"].as_array().expect("parts"))
            .filter(|p| p["type"] == "text" && p.get("files").is_none())
            .map(|p| p["text"].to_string())
            .collect()
    };
    assert_eq!(
        texts(&full_json),
        texts(&compact_json),
        "тексты сообщений дословно"
    );

    let markers: Vec<&str> = compact
        .split("[truncated: showing 2000 of ")
        .skip(1)
        .map(|tail| tail.split(" chars]").next().unwrap_or(""))
        .collect();
    let max_total = markers
        .iter()
        .filter_map(|n| n.parse::<usize>().ok())
        .max()
        .expect("есть маркеры усечения");
    println!(
        "полный {} знаков, компакт {} знаков, сообщений {}, маркеров усечения {}, крупнейший вывод {}, \
         меток omitted {}, base64 в компакте: {}",
        full.chars().count(),
        compact.chars().count(),
        compact_json["messages"].as_array().map(Vec::len).unwrap_or(0),
        markers.len(),
        max_total,
        compact.matches("[omitted in compact:").count(),
        compact.contains("base64,")
    );
    assert!(!compact.contains("base64,"), "тела файлов остались");
}

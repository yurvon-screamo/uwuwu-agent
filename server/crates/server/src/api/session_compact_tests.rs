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

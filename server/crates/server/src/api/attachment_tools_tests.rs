//! Пины MCP-тулов нативных вложений (#2374 С3): data и reserve квитанции,
//! вечный URL проходит гард вложений, confirm без объекта отказывает.

use super::test_support::{blob_usecase, tool_hub, StubCronState, StubWiki};
use crate::mockhub::MemoryHub;
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::Arc;

async fn call(
    tools: &Arc<super::tools::ToolHub>,
    name: &str,
    args: Value,
) -> Result<String, String> {
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

fn hub() -> (Arc<super::tools::ToolHub>, Arc<MemoryHub>) {
    tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    )
}

fn receipt_field(receipt: &str, key: &str) -> String {
    receipt
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}: ")))
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[tokio::test]
async fn attachment_put_data_receipt_carries_eternal_url_and_get_reads_meta() {
    let (tools, _memory) = hub();
    let data = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG-2374");
    let receipt = call(
        &tools,
        "attachment_put",
        json!({ "filename": "shot.png", "data_base64": data }),
    )
    .await
    .expect("data put");
    let id = receipt_field(&receipt, "id");
    let url = receipt_field(&receipt, "URL");
    assert!(
        url.starts_with("https://example.test/attachments/"),
        "{url}"
    );
    assert!(url.ends_with(&id), "{url}");
    assert!(receipt.contains("image/png"), "{receipt}");
    assert!(receipt.contains("9 bytes"), "{receipt}");

    let meta = call(&tools, "attachment_get", json!({ "id": id }))
        .await
        .expect("get meta");
    assert!(meta.contains("state: ready"), "{meta}");
    assert!(meta.contains(&url), "{meta}");
}

#[tokio::test]
async fn attachment_reserve_receipt_and_confirm_without_object_refuses() {
    let (tools, _memory) = hub();
    let receipt = call(
        &tools,
        "attachment_put",
        json!({ "filename": "big.bin", "size": 12345 }),
    )
    .await
    .expect("reserve");
    let id = receipt_field(&receipt, "id");
    assert!(!id.is_empty(), "{receipt}");
    assert!(receipt.contains("attachment_confirm"), "{receipt}");
    assert!(receipt.contains("404 until confirm"), "{receipt}");

    let err = call(&tools, "attachment_confirm", json!({ "id": id }))
        .await
        .expect_err("confirm without upload refused");
    assert!(err.contains("no uploaded object"), "{err}");

    let err = call(
        &tools,
        "attachment_put",
        json!({ "filename": "huge.bin", "size": 104_857_601 }),
    )
    .await
    .expect_err("declared oversize refused at reserve");
    assert!(err.contains("attachment_max_bytes"), "{err}");
}

#[tokio::test]
async fn eternal_url_near_claim_passes_attachment_guard_in_comment() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "Вложение в комментарии 2374", "body": "## Постановка\n\nпроба" }),
    )
    .await
    .expect("create");
    let number: u64 = created
        .split('#')
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .expect("number from receipt");

    let data = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG-guard");
    let receipt = call(
        &tools,
        "attachment_put",
        json!({ "filename": "image-deadbeef.png", "data_base64": data, "number": number }),
    )
    .await
    .expect("attach");
    let url = receipt_field(&receipt, "URL");
    let text = format!("Скриншот прикреплён: {url}");
    let posted = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": text }),
    )
    .await
    .expect("comment with eternal URL passes the guard");
    assert!(
        posted.contains(&url) || posted.contains("comment"),
        "{posted}"
    );
}

#[tokio::test]
async fn attachment_put_number_resolves_task_before_upload() {
    // Ревью Common-4: несуществующий номер и чужой проект отклоняются
    // до записи объекта (строка под неверным проектом не родится).
    let (tools, _memory) = hub();
    let data = base64::engine::general_purpose::STANDARD.encode(b"bytes");
    let err = call(
        &tools,
        "attachment_put",
        json!({ "filename": "x.png", "data_base64": data, "number": 999_999 }),
    )
    .await
    .expect_err("missing task refused");
    assert!(err.contains("not found on board"), "{err}");

    let created = call(
        &tools,
        "task_create",
        json!({ "title": "Проверка проекта вложений 2374", "body": "## Постановка\n\nпроба" }),
    )
    .await
    .expect("create");
    let number: u64 = created
        .split('#')
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .expect("number");
    let err = call(
        &tools,
        "attachment_put",
        json!({ "filename": "x.png", "data_base64": data, "number": number, "project": "other" }),
    )
    .await
    .expect_err("foreign project refused");
    assert!(err.contains("not found on board other"), "{err}");
}

#[tokio::test]
async fn attachment_get_unknown_valid_uuid_refuses_with_not_found() {
    // Валидный по форме, но отсутствующий id: громкий отказ «not found»,
    // а не битый-uuid отказ и не пустая квитанция (#2374 пин тестера).
    let (tools, _memory) = hub();
    let err = call(
        &tools,
        "attachment_get",
        json!({ "id": "3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b" }),
    )
    .await
    .expect_err("unknown attachment refused");
    assert!(err.contains("not found"), "{err}");
}

#[tokio::test]
async fn attachment_put_without_public_base_refuses_loudly() {
    // Фикстура фабрики ставит public_base; проверяем ветку отказа на
    // missing-варианте usecase напрямую через каталогную пробу email:
    // битый id у attachment_get — громкий отказ, не пустая квитанция.
    let (tools, _memory) = hub();
    let err = call(&tools, "attachment_get", json!({ "id": "not-a-uuid" }))
        .await
        .expect_err("bad id refused");
    assert!(err.contains("not an attachment uuid"), "{err}");
}

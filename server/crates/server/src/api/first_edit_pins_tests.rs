//! Пины лёгкого носителя самой ранней правки тела (#2637, контур
//! тестировщика): контракт дескриптора `task_list` (NFT-1) и поле
//! `body_first_edit_at` на закрытых строках полного списка.
//! Равенство ранней метки на открытых строках, create-only и null
//! держат пины в tools_tests.rs; здесь — непокрытые ветки контракта.

use super::test_support::{blob_usecase, tool_hub, StubCronState, StubWiki};
use super::tools::ToolHub;
use crate::mockhub::MemoryHub;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::TaskBoardRepo;

/// Фикстура поверхности: ToolHub фабрики test_support (StubWiki-вики,
/// memory-blob) — доска читается напрямую через вернувшийся MemoryHub.
fn hub() -> (Arc<ToolHub>, Arc<MemoryHub>) {
    tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    )
}

async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

fn receipt_number(receipt: &str) -> u64 {
    receipt
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в квитанции")
}

/// NFT-1 (#2637): дескриптор `task_list` фиксирует контракт поля —
/// имя, формат RFC3339 UTC, семантику «earliest recorded» (создание —
/// первая ревизия) и null-случай; потребитель (крон) читает свежесть
/// по этому описанию без полной истории.
#[test]
fn task_list_descriptor_carries_body_first_edit_at_contract() {
    // Arrange + Act: каталог дескрипторов, инструмент task_list.
    let catalog = super::tools::tool_descriptors();
    let list_tool = catalog
        .as_array()
        .expect("дескрипторы — массив")
        .iter()
        .find(|t| t["name"] == "task_list")
        .expect("task_list в дескрипторах");
    let description = list_tool["description"]
        .as_str()
        .expect("description task_list");

    // Assert: несущие слова контракта на месте.
    for marker in [
        "body_first_edit_at",
        "RFC3339 UTC",
        "earliest recorded",
        "first revision",
        "null when the row has no recorded body revisions",
    ] {
        assert!(
            description.contains(marker),
            "контракт поля в описании task_list: нет «{marker}»: {description}"
        );
    }
}

/// #2637: закрытая строка в полном списке (`include_closed=true`)
/// несёт то же поле с меткой своей ранней ревизии; по умолчанию
/// закрытые строки из списка исключены — поле их не возвращает.
#[tokio::test]
async fn task_list_include_closed_rows_carry_body_first_edit_at() {
    let (tools, memory) = hub();

    // Arrange: открытая и закрытая строки, у каждой — правки тела.
    let create = |title: &'static str, body: &'static str| {
        let tools = tools.clone();
        async move {
            let created = call(
                &tools,
                "task_create",
                json!({ "project": "uwuwu", "title": title, "body": body, "direct": true }),
            )
            .await
            .expect("create");
            receipt_number(&created)
        }
    };
    let rows_of = |args: Value| {
        let tools = tools.clone();
        async move {
            let list = call(&tools, "task_list", args).await.expect("list");
            serde_json::from_str::<Value>(&list).expect("ответ — JSON-массив")
        }
    };
    let find_row = |rows: &Value, number: u64| {
        rows.as_array()
            .expect("массив строк")
            .iter()
            .find(|r| r["number"] == json!(number))
            .cloned()
    };

    // Тела растут от версии к версии: shrink-гард мастера (#2624)
    // отказывает радикальной усадке коротких замен.
    let open_n = create("t2637: open row first edit", "открытая v1").await;
    call(
        &tools,
        "task_body",
        json!({ "project": "uwuwu", "number": open_n, "body": "открытая v1\n\nоткрытая v2 — тело выросло второй редакцией строки\n" }),
    )
    .await
    .expect("body v2 open");
    let closed_n = create("t2637: closed row first edit", "закрытая v1").await;
    call(
        &tools,
        "task_body",
        json!({ "project": "uwuwu", "number": closed_n, "body": "закрытая v1\n\nзакрытая v2 — тело выросло второй редакцией строки\n" }),
    )
    .await
    .expect("body v2 closed");

    // Ранняя метка закрытой строки — из полной истории до закрытия.
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": closed_n, "history": true }),
    )
    .await
    .expect("card with history");
    let closed_earliest = card
        .lines()
        .find(|l| l.contains("(earliest recorded)"))
        .expect("метка earliest recorded в истории закрытой строки")
        .split_whitespace()
        .next()
        .expect("метка — первый токен")
        .to_string();

    // Фикстура закрывает строку: результат (секция «Итог») обязателен —
    // молчаливое Done пустой строки гард отказывает законно.
    call(
        &tools,
        "task_body",
        json!({ "project": "uwuwu", "number": closed_n, "body": "## Итог\n\nготово\n\nзакрытая v1\n\nзакрытая v2 — тело выросло второй редакцией строки\nстрока продолжения объёма итогового тела закрытой строки\n" }),
    )
    .await
    .expect("result");
    memory
        .set_status("Задачи uwuwu", closed_n, uwuwu_domain::Status::Todo)
        .await
        .expect("seed todo for close");
    call(
        &tools,
        "task_close",
        json!({ "number": closed_n, "not_planned": false }),
    )
    .await
    .expect("close");

    // Act + Assert: по умолчанию закрытой строки нет; в полном списке
    // она несёт поле с ранней меткой, как открытая строка.
    let open_only = rows_of(json!({ "project": "uwuwu" })).await;
    assert!(
        find_row(&open_only, closed_n).is_none(),
        "закрытая строка исключена по умолчанию: {open_only}"
    );
    assert!(
        find_row(&open_only, open_n).is_some_and(|r| r["body_first_edit_at"].is_string()),
        "открытая строка несёт строковое поле: {open_only}"
    );

    let full = rows_of(json!({ "project": "uwuwu", "include_closed": true })).await;
    let closed_row = find_row(&full, closed_n).expect("закрытая строка в полном списке");
    assert_eq!(
        closed_row["body_first_edit_at"],
        json!(closed_earliest),
        "закрытая строка несёт метку своей ранней ревизии: {closed_row}"
    );
}

//! Пины фабричного клиента на проводе /mcp (#2682 S1): вынесены из
//! `mcp.rs` в соседний файл по конвенции `api/` (Common ревью кода),
//! чтобы размер носителя не рос тестами.

use super::mcp::{router, McpState};
use crate::api::test_support::{blob_usecase, receipt_number, tool_hub, StubCronState, StubWiki};
use axum::Router;
use serde_json::{json, Value};
use std::sync::Arc;

/// #2682 S1(a): стенд с поименованным клиентом и фабричным списком
/// гейта — прямой пост без валидного `session` отклоняется до
/// гарда канала и до записи, с рецептом в тексте отказа.
pub(super) async fn factory_named_app(
    client_name: &str,
    factory_refs: &[&str],
) -> (Router, String, crate::api::oauth::support::TmpDir) {
    let (oauth_router, gate, _clock, dir) =
        crate::api::oauth::support::stand_with_factory_refs(factory_refs).await;
    let issued = crate::api::oauth::support::full_token(
        &oauth_router,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    gate.auth_server()
        .store()
        .patch_client(&issued.client_id, None, Some(client_name.to_string()), None)
        .await
        .expect("PATCH имени клиента")
        .expect("клиент существует");
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let app = router(Arc::new(McpState {
        tools,
        oauth: Some(gate),
    }));
    (app, issued.access, dir)
}

async fn wire_text(app: &Router, token: &str, name: &str, args: Value) -> (bool, String) {
    let (_, body) = crate::api::test_support::call_tool_wire(app, name, args, token).await;
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (body["result"]["isError"] == json!(true), text)
}

pub(super) async fn wire_ok(app: &Router, token: &str, name: &str, args: Value) -> String {
    let (is_error, text) = wire_text(app, token, name, args).await;
    assert!(!is_error, "{name} обязан пройти: {text}");
    text
}

#[tokio::test]
async fn factory_client_post_without_valid_session_is_refused_2682() {
    let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
    let created = wire_ok(
        &app,
        &token,
        "task_create",
        json!({ "title": "t: factory session", "body": "## Постановка\n\nx.\n" }),
    )
    .await;
    let number = receipt_number(&created);

    // (a) без session — отказ с рецептом; пост в ленту не попал.
    let (is_error, text) = wire_text(
        &app,
        &token,
        "task_comment",
        json!({ "number": number, "text": "пост без сессии" }),
    )
    .await;
    assert!(is_error, "фабричный пост без session отклонён: {text}");
    assert!(
        text.contains("`session` is required"),
        "рецепт обязательности в отказе: {text}"
    );
    assert!(
        text.contains("OPENCODE_SESSION_ID"),
        "источник значения в рецепте: {text}"
    );
    // До гарда канала: system-канал отклоняется раньше session-проверки
    // не должен — отказ обязан назвать session, а не канал.
    let (is_error, text) = wire_text(
        &app,
        &token,
        "task_comment",
        json!({ "number": number, "text": "пост в system без сессии", "channel": "system" }),
    )
    .await;
    assert!(is_error, "отклонён: {text}");
    assert!(
        text.contains("`session` is required") && !text.contains("not writable"),
        "проверка session стоит до гарда канала: {text}"
    );
    // Low-1: неразвёрнутый литерал и пробелы — тот же отказ (форма входа).
    for bogus in ["$OPENCODE_SESSION_ID", "   "] {
        let (is_error, text) = wire_text(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "мусорная сессия", "session": bogus }),
        )
        .await;
        assert!(is_error, "мусорная session отклонена: {text}");
        assert!(
            text.contains("`session` is required"),
            "тот же рецепт при мусорной форме: {text}"
        );
    }
    let card = wire_ok(
        &app,
        &token,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await;
    assert!(
        !card.contains("пост без сессии") && !card.contains("мусорная сессия"),
        "отклонённые посты в ленте отсутствуют: {card}"
    );
}

#[tokio::test]
async fn factory_client_post_with_unresolvable_session_passes_2682() {
    let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
    let created = wire_ok(
        &app,
        &token,
        "task_create",
        json!({ "title": "t: manual session", "body": "## Постановка\n\nx.\n" }),
    )
    .await;
    let number = receipt_number(&created);
    // (b) слово владельца 8537: разрешимость не проверяется —
    // переданная формально валидная session проходит с OAuth-штампом.
    wire_ok(
        &app,
        &token,
        "task_comment",
        json!({ "number": number, "text": "ручная сессия постит", "session": "ses_manual2682x" }),
    )
    .await;
    let card = wire_ok(
        &app,
        &token,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await;
    assert!(
        card.contains("actor: oauth/opencode"),
        "неразрешившаяся session принята с OAuth-штампом: {card}"
    );
}

#[tokio::test]
async fn non_factory_client_post_without_session_passes_2682() {
    let (app, token, _dir) = factory_named_app("Grok", &["opencode"]).await;
    let created = wire_ok(
        &app,
        &token,
        "task_create",
        json!({ "title": "t: external client", "body": "## Постановка\n\nx.\n" }),
    )
    .await;
    let number = receipt_number(&created);
    // (c) клиент вне фабричного списка — прежний путь без обязательности.
    wire_ok(
        &app,
        &token,
        "task_comment",
        json!({ "number": number, "text": "внешний постит без сессии" }),
    )
    .await;
    let card = wire_ok(
        &app,
        &token,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await;
    assert!(
        card.contains("actor: oauth/Grok"),
        "внешний клиент как прежде: {card}"
    );
}

#[tokio::test]
async fn factory_client_post_with_holder_session_stamps_role_2682() {
    let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
    let created = wire_ok(
        &app,
        &token,
        "task_create",
        json!({ "title": "t: holder session", "body": "## Постановка\n\nx.\n" }),
    )
    .await;
    let number = receipt_number(&created);
    let session = "ses_holder2682";
    wire_ok(
        &app,
        &token,
        "task_claim",
        json!({ "number": number, "session": session }),
    )
    .await;
    // (d) сессия-держатель фабричного клиента штампуется ролью слота.
    wire_ok(
        &app,
        &token,
        "task_comment",
        json!({ "number": number, "text": "пост держателя ячейки", "session": session }),
    )
    .await;
    let card = wire_ok(
        &app,
        &token,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await;
    assert!(
        card.contains("actor: developer"),
        "роль слота — автор поста: {card}"
    );
    assert!(
        !card.contains("oauth/opencode"),
        "фабричный клиент не схлопывает роль сессии: {card}"
    );
}

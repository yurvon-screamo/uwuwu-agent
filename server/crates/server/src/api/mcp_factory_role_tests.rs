//! Пины основного сценария #2682 на проводе /mcp: держатель-сессия
//! фабричного клиента постит с `session` в пользовательский канал —
//! штамп автора равен роли слота (не OAuth-фолбэк).

use super::mcp_factory_tests::{factory_named_app, wire_ok};
use serde_json::json;

#[tokio::test]
async fn factory_holder_session_post_in_user_channel_is_stamped_role_2682() {
    let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
    let created = wire_ok(
        &app,
        &token,
        "task_create",
        json!({ "title": "t: holder user post", "body": "## Постановка\n\nx.\n" }),
    )
    .await;
    let number = crate::api::test_support::receipt_number(&created);
    let session = "ses_holder_user_2682";
    wire_ok(
        &app,
        &token,
        "task_claim",
        json!({ "number": number, "session": session }),
    )
    .await;
    // BDD #2682: сессия-держатель постит с session в любом канале,
    // включая user — пост принят, автор — роль сессии (developer).
    wire_ok(
        &app,
        &token,
        "task_comment",
        json!({
            "number": number,
            "text": "вопрос владельца от держателя сессии",
            "channel": "user",
            "session": session,
        }),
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
        card.contains("вопрос владельца от держателя сессии"),
        "пост в user-канале в ленте: {card}"
    );
    assert!(
        card.contains("actor: developer"),
        "штамп автора — роль слота, не OAuth: {card}"
    );
    assert!(
        !card.contains("actor: oauth/opencode"),
        "фабричный клиент не схлопывает роль сессии: {card}"
    );
}

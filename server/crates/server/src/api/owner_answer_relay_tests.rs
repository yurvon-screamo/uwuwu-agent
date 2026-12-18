//! #2733 (tester): релей `owner_answer` в окне Review → In Progress.
//! Второй канонический вход слова владельца (UC-57): ответ,
//! использованный на возврате из Review в работу, уходит в user-ленту
//! комментарием владельца со штампом релея и виден в карточке
//! `task_get` как `actor: owner/owner_answer`.

use super::test_support::{blob_usecase, receipt_number, tool_hub, StubCronState, StubWiki};
use super::tools::ToolHub;
use crate::mockhub::MemoryHub;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::TaskBoardRepo;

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

/// #2733: слово владельца в окне Review → In Progress (direct-строка:
/// In Progress → Review легален, Review → In Progress требует ответ)
/// постится комментарием владельца в канал user и читается в карточке.
/// Пин различает окно: мутация, глушащая релей для `UserReview`,
/// краснит его (остальные окна — Needs attention и Deleted — держат
/// свои пины).
#[tokio::test]
async fn task_edit_owner_answer_relay_in_review_window_2733() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "возврат из Review словом владельца", "body": "б", "direct": true }),
    )
    .await
    .expect("create direct");
    let n = receipt_number(&created);
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Review" }),
    )
    .await
    .expect("In Progress → Review для direct-строки легален");
    let answer = "владелец: вернуть в работу, поправить описание";
    let receipt = call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "In Progress", "owner_answer": answer }),
    )
    .await
    .expect("Review → In Progress со словом владельца");
    assert!(
        receipt.contains("relayed to the feed as owner comment"),
        "квитанция называет пост релея в окне Review → In Progress: {receipt}"
    );
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    let relay = feed
        .iter()
        .find(|c| c.body == answer)
        .expect("релейный комментарий в окне Review → In Progress");
    assert_eq!(relay.actor_kind, "owner", "актор строки — владелец");
    assert_eq!(
        relay.actor_ref.as_deref(),
        Some("owner_answer"),
        "штамп релея тот же, что в других окнах"
    );
    assert_eq!(
        relay.channel,
        uwuwu_usecase::CommentChannel::User,
        "канал — user"
    );
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("карточка после релея");
    assert!(
        card.contains("actor: owner/owner_answer"),
        "карточка показывает штамп релея: {card}"
    );
}

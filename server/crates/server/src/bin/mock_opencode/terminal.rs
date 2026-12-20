//! Терминальный хвост хода (#2793): контрольная ручка стенда и проекция
//! хвоста для проверки пробы хода на мёртвом/прерванном ходе.
//! Формы сняты живой пробой одноразового serve opencode 2.6.4 (20.12.2026):
//! repeatedly — `idle{outcome:"failed", error{type:"aborted"}}` поверх
//! ассистента без error; interrupt — `idle{outcome:"interrupted"}` +
//! ассистент `finish:"error"` с `error{type:"aborted"}`.

use super::tail::{message_tail_q, MessageQuery};
use super::*;

#[derive(Clone)]
pub(super) struct TerminalTurn {
    pub(super) form: String,
    pub(super) created_ms: u64,
    pub(super) error: Value,
}

/// POST /api/session/{id}/turn-outcome: {"form":"idle_failed"|"assistant_aborted",
/// "ms": age, "error": {...}} — те же ручки-идиомы, что у компакции;
/// неизвестный/отсутствующий form — 400 без записи хвоста.
/// {"clear": true} снимает терминальный хвост.
pub(super) async fn set_terminal_turn(store: Arc<Store>, id: String, body: Value) -> Resp {
    {
        let sessions = store.sessions.lock().expect("store");
        if !sessions.contains_key(&id) {
            return (StatusCode::NOT_FOUND, Json(json!({ "status": "404" })));
        }
    }
    if body["clear"].as_bool() == Some(true) {
        store.terminal_turns.lock().expect("terminal").remove(&id);
        tracing::info!(event = "mock.terminal_cleared", %id, "POST /session/{id}/turn-outcome");
        return (
            StatusCode::OK,
            Json(json!({ "data": { "id": id, "cleared": true } })),
        );
    }
    let form = match body["form"].as_str() {
        Some(f) if f == "idle_failed" || f == "assistant_aborted" => f.to_string(),
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "400",
                    "error": "unknown form",
                    "form": other,
                })),
            );
        }
    };
    let ms = body["ms"].as_u64().unwrap_or(0);
    let created_ms = now_ms().saturating_sub(ms);
    let default_error = if form == "assistant_aborted" {
        json!({ "type": "aborted", "message": "Step interrupted" })
    } else {
        json!({
            "type": "aborted",
            "message": "Execution was interrupted repeatedly and will not be resumed automatically"
        })
    };
    let error = if body["error"].is_object() {
        body["error"].clone()
    } else {
        default_error
    };
    store.terminal_turns.lock().expect("terminal").insert(
        id.clone(),
        TerminalTurn {
            form: form.clone(),
            created_ms,
            error,
        },
    );
    tracing::info!(
        event = "mock.terminal_turn",
        %id,
        %form,
        created_ms,
        "POST /session/{id}/turn-outcome"
    );
    (
        StatusCode::OK,
        Json(json!({ "data": { "id": id, "form": form, "created": created_ms } })),
    )
}

/// Хвост терминального хода (desc, свежайшее первым) или None — ручка не
/// ставилась. Форма обоих носителей — срез 0/живая проба 2.6.4 (#2793).
pub(super) fn terminal_tail(store: &Store, id: &str) -> Option<Vec<Value>> {
    let turn = store
        .terminal_turns
        .lock()
        .expect("terminal")
        .get(id)?
        .clone();
    let c = turn.created_ms;
    let user = json!({
        "id": format!("msg_term_user_{c}"),
        "type": "user",
        "time": { "created": c.saturating_sub(200) },
    });
    if turn.form == "assistant_aborted" {
        let idle = json!({
            "id": format!("msg_term_idle_{c}"),
            "type": "idle",
            "outcome": "interrupted",
            "time": { "created": c },
        });
        let assistant = json!({
            "id": format!("msg_term_asst_{c}"),
            "type": "assistant",
            "role": "assistant",
            "time": {
                "created": c.saturating_sub(300),
                "firstToken": c.saturating_sub(200),
                "streamed": c.saturating_sub(50),
                "completed": c,
            },
            "finish": "error",
            "error": turn.error,
            "content": [],
        });
        return Some(vec![idle, assistant, user]);
    }
    let idle = json!({
        "id": format!("msg_term_idle_{c}"),
        "type": "idle",
        "outcome": "failed",
        "error": turn.error,
        "time": { "created": c },
    });
    let assistant = json!({
        "id": format!("msg_term_asst_{c}"),
        "type": "assistant",
        "role": "assistant",
        "time": { "created": c.saturating_sub(300), "completed": c.saturating_sub(300) },
        "finish": "error",
        "content": [],
    });
    Some(vec![idle, assistant, user])
}

/// GET /api/session/{id}/message: терминальный хвост держит ту же
/// пагинацию (limit/order/cursor), что message_tail_q; без ручки — обычный
/// хвост мока.
pub(super) async fn message_tail_or_terminal(
    store: Arc<Store>,
    id: String,
    q: MessageQuery,
) -> Resp {
    let Some(mut data) = terminal_tail(&store, &id) else {
        return message_tail_q(store, id, q).await;
    };
    if q.order.as_deref() == Some("asc") {
        data.reverse();
    }
    let offset = q
        .cursor
        .as_deref()
        .and_then(|c| c.strip_prefix("p"))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let chunk: Vec<Value> = data
        .iter()
        .skip(offset)
        .take(q.limit.unwrap_or(usize::MAX))
        .cloned()
        .collect();
    let next = if offset + chunk.len() < data.len() {
        format!("p{}", offset + chunk.len())
    } else {
        String::new()
    };
    (
        StatusCode::OK,
        Json(json!({ "data": chunk, "cursor": { "previous": "", "next": next } })),
    )
}

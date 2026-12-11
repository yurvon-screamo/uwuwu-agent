use super::*;

/// Фазы многосообщного хода (#1209, наблюдённая модель пробы): стрим
/// (finish=None) → ловушка для старого условия (шаг finish='tool-calls',
/// is_latest=true — зазор после тула) → финал finish='stop'. Окна —
/// ручки MOCK_TURN_STREAM_MS / MOCK_TURN_TRAP_MS (дефолты под поллинг
/// раннера 2с, reply_poll_ms); контракт-тест формы (#1254) растягивает
/// стрим-окно — проба детерминированно попадает в фазу.
/// Форма — живой опенкод 2.3 (пин #1254): обёртка {data:[...]}, у
/// assistant created/firstToken/streamed (финал + completed),
/// time.updated нет ни у одного события (в т.ч. у user).
pub(super) fn turn_tail(turn_ms: u64, stream_ms: u64, trap_ms: u64) -> Value {
    const STEP_TEXT: &str = "промежуточный шаг хода";
    const FINAL_TEXT: &str = "turn final ok";
    let now = now_ms();
    let step1 = json!({
        "type": "assistant",
        "role": "assistant",
        "time": {
            "created": turn_ms,
            "firstToken": turn_ms + 10,
            "streamed": turn_ms + 20,
        },
        "content": [
            { "type": "text", "text": STEP_TEXT },
            { "type": "tool", "state": { "status": "completed" } },
        ],
    });
    let user = json!({
        "type": "user",
        "time": { "created": turn_ms - 100 },
    });
    if now < turn_ms + stream_ms {
        // стримится: без finish — не ответ
        let mut msg = step1.clone();
        msg["finish"] = Value::Null;
        return json!({ "data": [msg, user] });
    }
    if now < turn_ms + trap_ms {
        // шаг завершён, ход продолжается — ловушка finished+is_latest
        let mut msg = step1.clone();
        msg["finish"] = json!("tool-calls");
        return json!({ "data": [msg, user] });
    }
    let final_msg = json!({
        "type": "assistant",
        "role": "assistant",
        "time": {
            "created": turn_ms + trap_ms,
            "firstToken": turn_ms + trap_ms + 10,
            "streamed": turn_ms + trap_ms + 20,
            // completed — момент завершения хода, не момент запроса: старение
            // turn_ms (#1313 V5) уводит активность в прошлое, сталл-тишина копится
            "completed": (turn_ms + trap_ms).min(now),
        },
        "finish": "stop",
        "tokens": { "input": 1234, "output": 50, "reasoning": 0,
                    "cache": { "read": 0, "write": 0 } },
        "content": [{ "type": "text", "text": FINAL_TEXT }],
    });
    json!({ "data": [final_msg, step1, user] })
}

pub(super) async fn message_tail(store: Arc<Store>, id: String) -> Resp {
    let sessions = store.sessions.lock().expect("store");
    match sessions.get(&id) {
        Some(s) if s.turn_ms.is_some() => {
            let tail = turn_tail(
                s.turn_ms.expect("turn_ms checked"),
                store.turn_stream_ms,
                store.turn_trap_ms,
            );
            (StatusCode::OK, Json(tail))
        }
        Some(s) => {
            let mut tail = tail_shell_msgs(s);
            tail_compactions(s, &mut tail);
            tail_reply(s, &mut tail);
            (StatusCode::OK, Json(json!({ "data": tail })))
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

fn tail_shell_msgs(s: &MockSession) -> Vec<Value> {
    let tail: Vec<Value> = s
        .shell_messages
        .iter()
        .rev()
        .map(|(created_ms, command, output)| {
            let size = output.len() as u64;
            json!({
                "id": format!("msg_sh_{}", created_ms),
                "type": "shell",
                "time": { "created": created_ms, "completed": created_ms },
                "shellID": format!("sh_{}", created_ms),
                "command": command,
                "status": "exited",
                "exit": 0,
                "output": { "output": output, "cursor": size, "size": size, "truncated": false },
            })
        })
        .collect();
    tail
}

fn tail_compactions(s: &MockSession, tail: &mut Vec<Value>) {
    // Завершённая компакция (#1993): ход саммари пишет сообщение
    // в хвост и уводит активность вперёд вердикта — wakeup-срез
    // считает старый вердикт своим. Порядок desc: свежее первым.
    if let Some(created_ms) = s.compacted_ms {
        tail.insert(
            0,
            json!({
                "id": "msg_compacted",
                "type": "compaction",
                "status": "completed",
                "reason": "manual",
                "time": { "created": created_ms, "completed": created_ms },
            }),
        );
    }
    // Незавершённая компакция (#1857): свежайшее сообщение хвоста
    // (desc — первым) — running-компакция; форма — живая схема
    // исполнителя 2.4.3 (Session.Message.Compaction.Running)
    if let Some(created_ms) = s.compaction_ms {
        tail.insert(
            0,
            json!({
                "id": "msg_comp_running",
                "type": "compaction",
                "status": "running",
                "reason": "manual",
                "time": { "created": created_ms },
            }),
        );
    }
}

fn tail_reply(s: &MockSession, tail: &mut Vec<Value>) {
    let msg = if let Some((created_ms, text)) = &s.reply {
        json!({
            "type": "assistant",
            "role": "assistant",
            "time": {
                "created": created_ms,
                "firstToken": created_ms + 10,
                "streamed": created_ms + 20,
                "completed": created_ms + 30,
            },
            "finish": "stop",
            "tokens": {
                "input": s.tokens_in, "output": s.tokens_out, "reasoning": 0,
                "cache": { "read": 0, "write": 0 }
            },
            "content": [{ "type": "text", "text": text }],
        })
    } else {
        json!({
            "type": "idle",
            "time": { "created": s.updated_ms },
        })
    };
    // Активность хвоста — свежайшее сообщение: ответ ассистента
    // после компакции должен стоять перед compaction-записью,
    // иначе активность сессии застывает на времени компакции.
    let reply_after_compaction = s.compaction_ms.is_none()
        && s.reply
            .as_ref()
            .is_some_and(|(created, _)| s.compacted_ms.is_none_or(|c| *created > c));
    if reply_after_compaction {
        tail.insert(0, msg);
    } else {
        tail.push(msg);
    }
}

pub(super) async fn export(store: Arc<Store>, id: String) -> Resp {
    let sessions = store.sessions.lock().expect("store");
    match sessions.get(&id) {
        Some(s) => (
            StatusCode::OK,
            Json(json!({ "data": format!(
                "# экспорт {}\n\nagent: {}\ntitle: {}\noutcome: {}\n",
                s.id, s.agent, s.title, s.outcome
            )})),
        ),
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

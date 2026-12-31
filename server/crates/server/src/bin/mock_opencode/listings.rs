use super::*;

#[derive(serde::Deserialize)]
pub(super) struct ListQuery {
    pub(super) limit: Option<usize>,
    pub(super) cursor: Option<String>,
}

pub(super) async fn list_sessions(store: Arc<Store>, q: Query<ListQuery>) -> Resp {
    let sessions = store.sessions.lock().expect("store");
    // мёртвые (удалённые) в списке не числятся — семантика реального
    // опенкода, на неё опирается busy-учёт CUP (#1231); list и GET
    // согласованы (контракт second source #1163). lost-ручка #1288 —
    // осознанное расхождение: сессия скрыта из list (union-скан не
    // «знает» её), GET при этом отвечает 200 (probe Alive) — стенд
    // lost-resurrection
    let lost_dir = store.lost_directory.lock().expect("lost").clone();
    let mut list: Vec<Value> = sessions
        .values()
        .filter(|s| !s.dead && (lost_dir.is_empty() || s.directory != lost_dir))
        .map(session_json)
        .collect();
    drop(lost_dir);
    list.sort_by(|a, b| {
        a["id"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["id"].as_str().unwrap_or_default())
    });
    let page = std::env::var("MOCK_PAGE_LIMIT")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0);
    let Some(page_size) = page else {
        // живая форма 2.3 (пин #1254): список всегда обёрнут {data, cursor}
        return (
            StatusCode::OK,
            Json(serde_json::json!({ "data": list, "cursor": { "next": "" } })),
        );
    };
    // пагинация newest-first не моделируем — стабильный порядок по id:
    // контракт для сервера тот же (страница + cursor.next), iteration
    // по курсору e2e-фазой 4 (MOCK_PAGE_LIMIT=1)
    let offset = q
        .cursor
        .as_deref()
        .and_then(|c| c.strip_prefix("p"))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let chunk: Vec<Value> = list
        .iter()
        .skip(offset)
        .take(q.limit.unwrap_or(page_size).min(page_size))
        .cloned()
        .collect();
    let next = if offset + chunk.len() < list.len() {
        format!("p{}", offset + chunk.len())
    } else {
        String::new()
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({ "data": chunk, "cursor": { "next": next } })),
    )
}

pub(super) fn session_json(s: &MockSession) -> Value {
    // живая форма 2.3 (пин #1254): agent-ключ только у role-сессий,
    // у default отсутствует (не null); outcome null у живых
    let mut v = json!({
        "id": s.id,
        "title": s.title,
        "location": { "directory": s.directory },
        "time": {
            "created": s.updated_ms,
            "updated": s.updated_ms,
            "busy": if s.busy_ms == 0 { Value::Null } else { json!(s.busy_ms) },
            "idle": if s.idle_ms == 0 { Value::Null } else { json!(s.idle_ms) },
            "viewed": if s.idle_ms == 0 { Value::Null } else { json!(s.idle_ms) },
        },
        "outcome": if s.outcome.is_empty() { Value::Null } else { json!(s.outcome) },
        "tokens": { "input": s.tokens_in, "output": s.tokens_out },
    });
    if !s.agent.is_empty() {
        v["agent"] = json!(s.agent);
    }
    // Живая форма (#2291): parentID только у дочерних, строкой; у
    // корневых ключа нет вовсе (не null).
    if let Some(parent) = &s.parent_id {
        v["parentID"] = json!(parent);
    }
    // Session.Info.model живой формы (#1923): источник текущей модели
    // для идемпотентного switch_model (совпадающая модель — без POST).
    if !s.model.is_empty() {
        let (provider, id) = s.model.split_once('/').unwrap_or((&s.model, ""));
        // Живая форма 2.4.4 (ревью Common-1): opencode нормализует
        // отсутствующий вариант в "default" — мок обязан отдавать то же,
        // иначе стенд не ловит вечный POST на карте без #variant.
        let m = json!({
            "providerID": provider,
            "id": id,
            "variant": s.model_variant.as_deref().unwrap_or("default")
        });
        v["model"] = m;
    }
    v
}

pub(super) async fn get_session(store: Arc<Store>, id: String) -> Resp {
    let sessions = store.sessions.lock().expect("store");
    match sessions.get(&id) {
        Some(s) if !s.dead => (StatusCode::OK, Json(session_json(s))),
        _ => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

pub(super) async fn delete_session(store: Arc<Store>, id: String) -> Resp {
    let removed = store.sessions.lock().expect("store").remove(&id);
    tracing::info!(event = "mock.session_deleted", %id, "DELETE /session");
    if removed.is_some() {
        (StatusCode::OK, Json(json!({ "data": { "id": id } })))
    } else {
        (StatusCode::NOT_FOUND, Json(json!({ "status": "404" })))
    }
}

pub(super) async fn export(store: Arc<Store>, id: String) -> Resp {
    // Env-режим обрыва целого экспорта (#2562): живая сессия отвечает
    // Null-телом — клиент обязан уйти в fallback-сборку из листинга.
    if std::env::var("MOCK_EXPORT_NULL").is_ok() {
        let exists = store.sessions.lock().expect("store").contains_key(&id);
        if exists {
            return (StatusCode::OK, Json(Value::Null));
        }
    }
    let sessions = store.sessions.lock().expect("store");
    match sessions.get(&id) {
        // Живая форма opencode 2.3 (#2270): объект {info, messages} под
        // data-обёрткой; прежняя текстовая строка сохранена user-частью,
        // чтобы подстроковые потребители транскрипта не сломались.
        Some(s) => (
            StatusCode::OK,
            Json(json!({ "data": {
                "info": { "id": s.id, "title": s.title },
                "messages": [
                    {
                        "info": { "role": "user" },
                        "parts": [{ "type": "text", "text": format!(
                            "# экспорт {}\n\nagent: {}\ntitle: {}\noutcome: {}\n",
                            s.id, s.agent, s.title, s.outcome
                        ), "files": [
                            // uwuwu#2977: тело файла — data URL, в компакте метка.
                            { "mime": "image/png", "name": "pasted.png",
                              "data": "data:image/png;base64,c2NyZWVu" }
                        ]}],
                    },
                    {
                        "info": { "role": "assistant" },
                        "parts": [
                            { "type": "reasoning", "text": "скрытое-рассуждение-2270" },
                            { "type": "text", "text": "ответ-2270",
                              "reasoningEncryptedContent": "enc-2270" },
                            { "type": "tool", "tool": "bash",
                              "state": {
                                  "input": { "command": "y".repeat(3000) },
                                  "output": "x".repeat(2500),
                                  // Форма opencode v2 (uwuwu#2977).
                                  "content": [{ "type": "text", "text": "v".repeat(2600) }],
                              } },
                        ],
                    },
                ],
            } })),
        ),
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

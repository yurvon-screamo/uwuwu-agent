use super::*;

/// GET /mcp (#2519): префлайт-справочник статуса MCP-серверов за
/// локацией. Форма 2.4.2 (стенд С0): `{location:{directory},
/// data:[{name,status:{status}}]}`; статус — store (дефолт connected).
pub(super) async fn mcp_status_view(store: Arc<Store>, directory: String) -> Resp {
    let raw = store.mcp_status.lock().expect("mcp_status").clone();
    let status = if raw.is_empty() { "connected" } else { &raw };
    tracing::info!(event = "mock.mcp_probe", directory = %directory, status,
        "GET /mcp");
    (
        StatusCode::OK,
        Json(json!({
            "location": {"directory": directory},
            "data": [{"name": "uwuwu", "status": {"status": status}}],
        })),
    )
}

/// Контрольное переключение статуса мока (#2519, прецедент
/// set_compaction_marker): {"status": "needs_auth"} — следующее GET /mcp
/// отдаёт этот статус. Рестарт мока не нужен.
pub(super) async fn set_mcp_status(store: Arc<Store>, body: Value) -> Resp {
    let status = body["status"].as_str().unwrap_or("connected").to_string();
    *store.mcp_status.lock().expect("mcp_status") = status.clone();
    tracing::info!(event = "mock.mcp_status_set", %status,
        "POST /mcp/status");
    (StatusCode::OK, Json(json!({"data": {"status": status}})))
}

/// POST /experimental/mcp/{server}/connect (#2658): живой serve на
/// connected-локации делает полный re-init снимка; мок записывает
/// переход и ставит статус connected. Ответ — 204 по контракту.
pub(super) async fn mcp_connect(store: Arc<Store>, server: String, directory: String) -> Response {
    store
        .mcp_transitions
        .lock()
        .expect("mcp_transitions")
        .push(("connect".to_string(), server.clone(), directory.clone()));
    *store.mcp_status.lock().expect("mcp_status") = "connected".to_string();
    tracing::info!(event = "mock.mcp_connect", %server, %directory,
        "POST /experimental/mcp/{server}/connect");
    StatusCode::NO_CONTENT.into_response()
}

/// POST /experimental/mcp/{server}/disconnect (#2658): запись
/// перехода + статус disabled (живая проба P0b: после disconnect
/// статус записи disabled, не absent).
pub(super) async fn mcp_disconnect(
    store: Arc<Store>,
    server: String,
    directory: String,
) -> Response {
    store
        .mcp_transitions
        .lock()
        .expect("mcp_transitions")
        .push(("disconnect".to_string(), server.clone(), directory.clone()));
    *store.mcp_status.lock().expect("mcp_status") = "disabled".to_string();
    tracing::info!(event = "mock.mcp_disconnect", %server, %directory,
        "POST /experimental/mcp/{server}/disconnect");
    StatusCode::NO_CONTENT.into_response()
}

/// GET /api/mcp/transitions (#2658, контроль): записанные переходы
/// по порядку — стенд-пины ассертят последовательность и локации.
pub(super) async fn mcp_transitions_view(store: Arc<Store>) -> Resp {
    let rows: Vec<Value> = store
        .mcp_transitions
        .lock()
        .expect("mcp_transitions")
        .iter()
        .map(|(action, server, directory)| {
            json!({"action": action, "server": server, "directory": directory})
        })
        .collect();
    (StatusCode::OK, Json(json!({"data": rows})))
}

/// Abort/interrupt (преемпшен #1259): мок принимает оба пути клиента.
/// busy-режим: abort снимает ход — сессия получает финальный ответ
/// («работа остановлена») и перестаёт держать busy-учёт сервера
/// (message_tail с finish=stop → idle); после #1231 (мок несёт
/// time.busy/time.idle) сюда ложится сброс busy.
pub(super) async fn abort_session(store: Arc<Store>, id: String) -> Resp {
    tracing::info!(event = "mock.session_aborted", %id, "POST /session/{id}/abort");
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            s.busy = false;
            s.reply = Some((now_ms(), "ход остановлен (abort)".into()));
            (StatusCode::OK, Json(json!({ "interrupted": true })))
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

/// POST /session/{id}/compact (#1221): нативный durable admission — мок
/// принимает заявку (compaction-сообщение обновляет активность сессии)
/// и записывает факт для e2e-наблюдаемости.
pub(super) async fn compact_session(store: Arc<Store>, id: String) -> Resp {
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            s.updated_ms = now_ms();
            s.compacted_ms = Some(s.updated_ms);
            store.compacts.lock().expect("compacts").push(id.clone());
            tracing::info!(event = "mock.session_compacted", %id, "POST /session/{id}/compact");
            (StatusCode::OK, Json(json!({})))
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

/// GET /model (#1221): каталог моделей из живых сессий мока с общим
/// лимитом окна MOCK_CONTEXT_LIMIT (деф. 100000) — компакт-проба
/// матчит providerID+modelID против лимита.
pub(super) async fn model_catalog(store: Arc<Store>) -> Resp {
    let limit: u64 = cfg("MOCK_CONTEXT_LIMIT", "100000")
        .parse()
        .unwrap_or(100_000);
    let sessions = store.sessions.lock().expect("store");
    let mut models: Vec<String> = sessions
        .values()
        .map(|s| s.model.clone())
        .filter(|m| !m.is_empty())
        .collect();
    drop(sessions);
    models.sort();
    models.dedup();
    let items: Vec<Value> = models
        .iter()
        .filter_map(|m| m.split_once('/'))
        .map(|(p, i)| json!({ "providerID": p, "modelID": i, "limit": { "context": limit } }))
        .collect();
    tracing::info!(
        event = "mock.model_catalog",
        count = items.len(),
        "GET /model"
    );
    (StatusCode::OK, Json(Value::Array(items)))
}

/// Стендовая ручка времени: все отметки сессии -= ms (сатаурирующий
/// вычет). Дример-сценарии стенда: сессия «уснула» 31+ минут назад без
/// реального ожидания; revival = свежий prompt + повторный age.
/// Форма 2.3 (пин #1254): time.updated в сообщениях нет — активность
/// хвоста читается по цепочке created-полей, поэтому reply/turn сдвигаются
/// наравне с updated_ms (контракт ручки «сессия замерла N минут назад»).
pub(super) async fn age_session(store: Arc<Store>, id: String, body: Value) -> Resp {
    let ms = body["ms"].as_u64().unwrap_or(0);
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            s.updated_ms = s.updated_ms.saturating_sub(ms);
            if let Some((created, _)) = &mut s.reply {
                *created = created.saturating_sub(ms);
            }
            if let Some(turn) = &mut s.turn_ms {
                *turn = turn.saturating_sub(ms);
            }
            let updated = s.updated_ms;
            tracing::info!(event = "mock.session_aged", %id, by_ms = ms, updated,
                "POST /session/{id}/age");
            (
                StatusCode::OK,
                Json(json!({ "data": { "id": id, "updated": updated } })),
            )
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

/// Незавершённая компакция (#1857, контроль-ручка e2e): {"ms": age} —
/// running-компакция возраста age становится свежайшим сообщением хвоста
/// (сталл-гейт компакции видит маркер); {"ms": 0} — маркер снят
/// (компакция завершилась). created = now - age: возраст растёт реальным
/// временем, как у живого журнала.
pub(super) async fn set_compaction_marker(store: Arc<Store>, id: String, body: Value) -> Resp {
    let ms = body["ms"].as_u64().unwrap_or(0);
    let marker = (ms > 0).then(|| now_ms().saturating_sub(ms));
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            s.compaction_ms = marker;
            tracing::info!(event = "mock.compaction_marker", %id, ms,
                marker_set = marker.is_some(), "POST /session/{id}/compaction");
            (
                StatusCode::OK,
                Json(json!({ "data": { "id": id, "compaction": marker } })),
            )
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

use super::*;

/// Пин агента слота (#1300, контракт opencode 2.3.2): 204, agent
/// персистится в сессию — сталл-пинги сервера проходят на стенде как в
/// живом opencode (404 = сессия умерла, честный Err на клиенте).
/// lost-ручка #1288: сессия в классе lost по directory (GET 200, list
/// скрывает, prompt/switch_agent → 404)
fn session_is_lost(store: &Store, directory: &str) -> bool {
    let lost = store.lost_directory.lock().expect("lost").clone();
    !lost.is_empty() && directory == lost
}

pub(super) async fn switch_agent(store: Arc<Store>, id: String, body: Value) -> StatusCode {
    let agent = body["agent"].as_str().unwrap_or_default().to_string();
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            // lost-ручка #1288: пин агента слота — классифицированный путь
            // доставки, lost-сессия отвечает 404 как prompt
            if session_is_lost(&store, &s.directory) {
                tracing::warn!(event = "mock.agent_lost", %id, "lost-directory ручка: switch_agent → 404");
                return StatusCode::NOT_FOUND;
            }
            // AFTER-ручка (serve-рассинхрон #16): запись в сессию отклоняется
            // ДО обновления активности — иначе успешный пин «оживляет» сессию
            // и сталл-пинг замолкает (инцидент: доставка падала целиком,
            // активность не двигалась, ретрай на каждом тике)
            if store.prompt_404_after > 0 {
                let n = store.prompt_ok.fetch_add(1, Ordering::SeqCst) + 1;
                if n > store.prompt_404_after {
                    tracing::warn!(event = "mock.agent_lost", %id, attempt = n,
                        after = store.prompt_404_after, "AFTER-ручка: switch_agent → 404");
                    return StatusCode::NOT_FOUND;
                }
            }
            tracing::info!(event = "mock.agent_switched", %id, %agent, "POST /session/:id/agent");
            s.agent = agent;
            s.updated_ms = now_ms();
            StatusCode::NO_CONTENT
        }
        None => StatusCode::NOT_FOUND,
    }
}

/// Смена модели живой сессии (#1923, контракт opencode 2.4.4): 204,
/// модель персистится и отдаётся GET /session. lost-ручка #1288 — 404,
/// как у прочих записей в сессию (доставка ретраится тиком).
pub(super) async fn switch_model(store: Arc<Store>, id: String, body: Value) -> StatusCode {
    let provider = body["model"]["providerID"].as_str().unwrap_or_default();
    let model_id = body["model"]["id"].as_str().unwrap_or_default();
    let variant = body["model"]["variant"].as_str();
    let target = format!(
        "{provider}/{model_id}{}",
        variant.map(|v| format!("#{v}")).unwrap_or_default()
    );
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            if session_is_lost(&store, &s.directory) {
                tracing::warn!(event = "mock.model_lost", %id, "lost-directory ручка: switch_model → 404");
                return StatusCode::NOT_FOUND;
            }
            s.model = format!("{provider}/{model_id}");
            s.model_variant = variant.map(str::to_string);
            s.updated_ms = now_ms();
            tracing::info!(event = "mock.model_switched", %id, %target, "POST /session/:id/model");
            StatusCode::NO_CONTENT
        }
        None => StatusCode::NOT_FOUND,
    }
}

pub(super) async fn create_session(
    store: Arc<Store>,
    counter: Arc<AtomicU64>,
    salt: u32,
    mode: String,
    _headers: HeaderMap,
    body: Value,
) -> Resp {
    let n = counter.fetch_add(1, Ordering::SeqCst);
    let id = format!("ses_mock{n:04}{salt:08x}");
    let model = format!(
        "{}/{}",
        body["model"]["providerID"].as_str().unwrap_or_default(),
        body["model"]["id"].as_str().unwrap_or_default()
    );
    let created_ms = now_ms();
    let zombie_ms = body["busy_ms_ago"]
        .as_u64()
        .map(|ago| created_ms.saturating_sub(ago));
    let updated_ms = body["updated_ms_ago"]
        .as_u64()
        .map(|ago| created_ms.saturating_sub(ago))
        .unwrap_or(zombie_ms.unwrap_or(created_ms));
    let session = MockSession {
        id: id.clone(),
        agent: body["agent"].as_str().unwrap_or_default().to_string(),
        title: body["title"].as_str().unwrap_or_default().to_string(),
        directory: body["location"]["directory"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        model,
        model_variant: body["model"]["variant"].as_str().map(str::to_string),
        parent_id: body["parentID"].as_str().map(str::to_string),
        updated_ms,
        outcome: String::new(),
        tokens_in: 0,
        tokens_out: 0,
        busy: false,
        // Дев-ручка стенда: зомби старит оба поля; V7 даёт старый busy
        // при свежем updated — длинный живой ход (#1547).
        busy_ms: zombie_ms.unwrap_or(0),
        idle_ms: 0,
        dead: mode == "dead",
        reply: None,
        turn_ms: None,
        shell_messages: Vec::new(),
        compaction_ms: None,
        compacted_ms: None,
    };
    tracing::info!(event = "mock.session_created", id = %id,
        agent = %session.agent, title = %session.title, "POST /session");
    store
        .sessions
        .lock()
        .expect("store")
        .insert(id.clone(), session);
    (StatusCode::OK, Json(json!({ "data": { "id": id } })))
}

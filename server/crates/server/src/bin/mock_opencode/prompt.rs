use super::agent_act::work_like_agent;
use super::logic::{mcp_with_session, McpCtx};
use super::*;

pub(super) async fn prompt(
    store: Arc<Store>,
    mode: String,
    step_ms: u64,
    mcp_url: String,
    mcp_token: String,
    id: String,
    body: Value,
) -> Resp {
    let text = body["text"].as_str().unwrap_or_default().to_string();
    let Some(session) = store.sessions.lock().expect("store").get(&id).cloned() else {
        return (StatusCode::NOT_FOUND, Json(json!({ "status": "404" })));
    };
    if prompt_refused(&store, &session, &id) {
        return (StatusCode::NOT_FOUND, Json(json!({ "status": "404" })));
    }
    tracing::info!(event = "mock.prompt", %id, len = text.len(),
        head = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default(),
        body = %text, "POST /prompt");
    if let Some(resp) = prompt_touch(&store, &id, &text, &mode) {
        return resp;
    }
    prompt_dispatch(
        store,
        PromptCall {
            mode,
            step_ms,
            mcp: McpCtx {
                base: mcp_url,
                token: mcp_token,
                project: String::new(),
                with_session: mcp_with_session(),
            },
        },
        id.clone(),
        text,
        session,
    )
    .await;
    (StatusCode::OK, Json(json!({ "data": { "id": id } })))
}

fn prompt_refused(store: &Store, session: &MockSession, id: &str) -> bool {
    // lost-ручки стенда #1288: отказ доставки до любых эффектов хода —
    // сессия остаётся в store (GET 200 → probe Alive) и в списке (десинк)
    // либо скрыта по directory (lost-resurrection). Нумерация попыток
    // доставки общая: порог AFTER отсчитывает успешные доставки.
    if session_is_lost(store, &session.directory) {
        tracing::warn!(event = "mock.prompt_lost", %id, "lost-directory ручка: prompt → 404");
        return true;
    }
    if store.prompt_404_after > 0 {
        let n = store.prompt_ok.fetch_add(1, Ordering::SeqCst) + 1;
        if n > store.prompt_404_after {
            tracing::warn!(event = "mock.prompt_lost", %id, attempt = n,
                after = store.prompt_404_after, "AFTER-ручка: prompt → 404");
            return true;
        }
    }
    false
}

fn prompt_touch(store: &Arc<Store>, id: &str, text: &str, mode: &str) -> Option<Resp> {
    let mut sessions = store.sessions.lock().expect("store");
    if let Some(s) = sessions.get_mut(id) {
        s.updated_ms = now_ms();
        s.busy_ms = now_ms(); // Started: ход в полёте (CUP-учёт, #1231)

        if mode == "busy" {
            // ход «висит»: busy-носитель жертв преемпшена (#1259 e2e)
            s.busy = true;
        }
        // Маркер turn probe (#1209): сессия отвечает многосообщным ходом —
        // мгновенный реплай не ставится, message_tail строит фазы пробы
        if text.contains("turn probe") {
            s.turn_ms = Some(now_ms());
            s.reply = None;
            return Some((StatusCode::OK, Json(json!({ "data": { "id": id } }))));
        }
        // любой не-turn ход гасит залипший turn-режим: фазы пробы —
        // ровно один ход, иначе следующие сообщения сессии молчат
        // (вскрыто media-сценарием #1171)
        s.turn_ms = None;
        // реплай бота готов сразу (storm/busy — исключения: storm прерывает
        // без ответа, busy держит ход «висящим» — #1259 e2e)
        if mode != "storm" && mode != "busy" {
            let tail = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or_default();
            s.reply = Some((now_ms(), format!("мок-ответ на: {tail}")));
            // ход мгновенно завершён — idle ≥ busy (контракт бинаря 2.3.0,
            // сверено #1231): завершённый plain-ход не держит CUP-кап
            // (#1313 V5 — иначе dev-сессии висят busy 30 мин до зомби-гарда)
            s.idle_ms = now_ms();
        }
    }
    drop(sessions);
    None
}

pub(super) struct PromptCall {
    pub(super) mode: String,
    pub(super) step_ms: u64,
    pub(super) mcp: McpCtx,
}

async fn prompt_dispatch(
    store: Arc<Store>,
    call: PromptCall,
    id: String,
    text: String,
    session: MockSession,
) {
    let PromptCall { mode, step_ms, mcp } = call;
    let mode = mode.as_str();
    let mcp_url = &mcp.base;
    let mcp_token = &mcp.token;
    match mode {
        // шторм: мгновенное прерывание, ноль токенов (пустышка)
        "storm" => {
            let mut sessions = store.sessions.lock().expect("store");
            if let Some(s) = sessions.get_mut(&id) {
                s.outcome = "interrupted".into();
                s.idle_ms = now_ms(); // прерванный ход завершён (CUP-учёт)
            }
            tracing::warn!(event = "mock.storm_interrupted", %id, "шторм-сценарий");
        }
        // агент: отработать по промпту через MCP uwuwu (один «прогон»)
        "agent" => {
            let free = {
                let mut sessions = store.sessions.lock().expect("store");
                sessions
                    .get_mut(&id)
                    .map(|s| {
                        if s.busy {
                            false
                        } else {
                            s.busy = true;
                            true
                        }
                    })
                    .unwrap_or(false)
            };
            if free {
                let store2 = store.clone();
                let mcp_url = mcp_url.clone();
                let mcp_token = mcp_token.clone();
                let prompt_text = text.clone();
                tokio::spawn(async move {
                    work_like_agent(store2, mcp_url, mcp_token, session, prompt_text, step_ms)
                        .await;
                });
            }
        }
        "busy" => {
            // ход «висит» до abort — completion не нужен (#1259 e2e)
        }
        _ => {
            // plain/idle/gate: ход завершается после step_ms — idle-марка
            // снимает zombie-busy CUP-учёта, токены поворота кормят
            // компакт-пробу занятости (#1221)
            let store2 = store.clone();
            let sid = id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(step_ms)).await;
                let mut sessions = store2.sessions.lock().expect("store");
                if let Some(s) = sessions.get_mut(&sid) {
                    s.busy = false;
                    s.updated_ms = now_ms();
                    s.idle_ms = now_ms();
                    s.outcome = "succeeded".into();
                    s.tokens_in = 900;
                    s.tokens_out = 100;
                }
            });
        }
    }
}

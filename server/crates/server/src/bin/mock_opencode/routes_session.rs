use super::routes::{gate_post_reject, gate_stub};
use super::*;

pub(super) fn routes_switch(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let mode = ctx.mode.clone();
    Router::new()
        .route(
            "/api/session/{id}/agent",
            post({
                let store = store.clone();
                let mode = mode.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    let store = store.clone();
                    async move {
                        if mode == "gate" {
                            return gate_post_reject();
                        }
                        switch_agent(store, id, body).await.into_response()
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/model",
            post({
                let store = store.clone();
                let mode = mode.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    let store = store.clone();
                    async move {
                        if mode == "gate" {
                            return gate_post_reject();
                        }
                        switch_model(store, id, body).await.into_response()
                    }
                }
            }),
        )
}
pub(super) fn routes_message(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let mode = ctx.mode.clone();
    Router::new()
        .route(
            "/api/session/{id}/message",
            get({
                let store = store.clone();
                let mode = mode.clone();
                move |Path(id): Path<String>, Query(q): Query<MessageQuery>| {
                    let store = store.clone();
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_stub();
                        }
                        message_tail_q(store, id, q).await.into_response()
                    }
                }
            }),
        )
        .route(
            "/api/experimental/session/{id}/export",
            get({
                let store = store.clone();
                move |Path(id): Path<String>| export(store, id)
            }),
        )
        .route(
            "/api/experimental/job",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                jobs_handler(params).await
            }),
        )
}
// Прямой shell без LLM (#1526): живой носитель
// исполняет команду синхронно и отвечает 204;
// в ленту ложится shell-сообщение со stdout.
// Семантика эмуляции task-env-gc.sh: вердикт-строка
// «ENV-GC <row> SWEPT» на каждый токен после
// литерала sweep; FOREIGN/DIRTY и пр. — дело
// реального скрипта (e2e 14c гоняет его живьём).
pub(super) async fn shell_command(store: Arc<Store>, id: String, body: Value) -> Response {
    let command = body["command"].as_str().unwrap_or_default().to_string();
    tracing::info!(event = "mock.shell", id = %id, command = %command, "POST /shell");
    let delay_ms: u64 = std::env::var("MOCK_CMD_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
    }
    let mut sessions = store.sessions.lock().expect("store");
    let Some(s) = sessions.get_mut(&id) else {
        return (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))).into_response();
    };
    let created = now_ms();
    let rows: Vec<String> = command
        .split_whitespace()
        .skip_while(|t| *t != "sweep")
        .skip(1)
        .map(str::to_string)
        .collect();
    let output: String = rows
        .iter()
        .map(|row| format!("ENV-GC {row} SWEPT"))
        .collect::<Vec<_>>()
        .join("\n");
    let output = if output.is_empty() {
        String::new()
    } else {
        format!("{output}\n")
    };
    s.shell_messages.push((created, command, output));
    (StatusCode::NO_CONTENT, Json(json!(null))).into_response()
}
// Живые фоновые джобы (#1823): MOCK_JOBS_FILE — ручка
// стенда: путь к JSON-файлу выдачи, читается на КАЖДЫЙ
// запрос (стенд переписывает файл между тиками без
// рестарта мока — прецедент per-request MOCK_CMD_DELAY_MS;
// env здесь не годится: процесс мока отдельный).
// Файл отсутствует/не задан — `{data: []}` (джобов нет).
// Штамп time.started — на совести стенда: свежий штамп =
// молодой джоб (подавление), древний = старый (пинг).
// Допущение single-session: sessionID из query логируется,
// но файл отдаётся как есть — мок односессионный, как и
// стенд; многосессионному стенду нужен per-session файл.
async fn jobs_handler(params: HashMap<String, String>) -> Response {
    let session_id = params.get("sessionID").cloned().unwrap_or_default();
    match std::env::var("MOCK_JOBS_FILE")
        .ok()
        .filter(|p| !p.is_empty())
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(body) => {
            tracing::info!(
                event = "mock.job",
                session_id,
                "GET /experimental/job (file)"
            );
            (StatusCode::OK, Json(body)).into_response()
        }
        None => (StatusCode::OK, Json(json!({ "data": [] }))).into_response(),
    }
}

/// Префлайт-прецедент (#2519): GET /mcp за локацией + контрольное
/// переключение статуса. Query — deepObject `location[directory]`
/// (стенд С0: плоский `directory` живой сервер игнорирует).
pub(super) fn routes_mcp(ctx: &RouteCtx) -> Router {
    use super::control::{mcp_status_view, set_mcp_status};
    let store = ctx.store.clone();
    Router::new()
        .route(
            "/api/mcp",
            get({
                let store = store.clone();
                move |Query(params): Query<HashMap<String, String>>| {
                    let store = store.clone();
                    async move {
                        let directory = params
                            .get("location[directory]")
                            .cloned()
                            .unwrap_or_default();
                        mcp_status_view(store, directory).await.into_response()
                    }
                }
            }),
        )
        .route(
            "/api/mcp/status",
            post({
                let store = store.clone();
                move |Json(body): Json<Value>| {
                    let store = store.clone();
                    async move { set_mcp_status(store, body).await.into_response() }
                }
            }),
        )
        // Актуализация снимка (#2658): connect/disconnect по
        // контракту живого serve (204, location[directory]) +
        // контрольный список переходов для стенд-пинов.
        .route(
            "/api/experimental/mcp/{server}/connect",
            post({
                let store = store.clone();
                move |Path(server): Path<String>, Query(params): Query<HashMap<String, String>>| {
                    let store = store.clone();
                    async move {
                        let directory = params
                            .get("location[directory]")
                            .cloned()
                            .unwrap_or_default();
                        super::control::mcp_connect(store, server, directory)
                            .await
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/api/experimental/mcp/{server}/disconnect",
            post({
                let store = store.clone();
                move |Path(server): Path<String>, Query(params): Query<HashMap<String, String>>| {
                    let store = store.clone();
                    async move {
                        let directory = params
                            .get("location[directory]")
                            .cloned()
                            .unwrap_or_default();
                        super::control::mcp_disconnect(store, server, directory)
                            .await
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/api/mcp/transitions",
            get({
                let store = store.clone();
                move || {
                    let store = store.clone();
                    async move {
                        super::control::mcp_transitions_view(store)
                            .await
                            .into_response()
                    }
                }
            }),
        )
}

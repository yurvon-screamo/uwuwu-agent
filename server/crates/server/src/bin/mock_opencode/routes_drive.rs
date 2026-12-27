use super::control::abort_session;
use super::routes::gate_post_reject;
use super::routes_session::shell_command;
use super::*;

pub(super) fn routes_prompt(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let mode = ctx.mode.clone();
    let step_ms = ctx.step_ms;
    let mcp_url = ctx.mcp_url.clone();
    let mcp_token = ctx.mcp_token.clone();
    Router::new().route(
        "/api/session/{id}/prompt",
        post({
            let store = store.clone();
            let mode = mode.clone();
            let step = step_ms;
            let mcp_url = mcp_url.clone();
            let mcp_token = mcp_token.clone();
            move |Path(id): Path<String>, Json(body): Json<Value>| {
                let store = store.clone();
                let mode = mode.clone();
                let mcp_url = mcp_url.clone();
                let mcp_token = mcp_token.clone();
                async move {
                    if mode == "gate" {
                        return gate_post_reject();
                    }
                    prompt(store, mode, step, mcp_url, mcp_token, id, body)
                        .await
                        .into_response()
                }
            }
        }),
    )
}

pub(super) fn routes_command_shell(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let mode = ctx.mode.clone();
    Router::new()
        .route(
            "/api/session/{id}/command",
            post({
                let mode = mode.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_post_reject();
                        }
                        // Прямой shell без LLM (#1526, вырезана slash-команда
                        // task-env-gc): живой носитель отвечает 204 после
                        // завершения shell-блока; в ленту ложится ОДНО
                        // shell-сообщение со stdout, user-сообщений и
                        // assistant-поворота нет. MOCK_CMD_DELAY_MS — ручка
                        // задержки: e2e видит, что цикл переживает
                        // медленный шелл (per-request бюджет покрывает
                        // длительность скрипта).
                        let name = body["name"].as_str().unwrap_or_default();
                        tracing::info!(event = "mock.command", id = %id, name, "POST /command");
                        (StatusCode::OK, Json(json!({}))).into_response()
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/shell",
            post({
                let store = store.clone();
                let mode = mode.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    let store = store.clone();
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_post_reject();
                        }
                        shell_command(store, id, body).await
                    }
                }
            }),
        )
}

pub(super) fn routes_special(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    Router::new()
        .route(
            "/api/session/{id}/interrupt",
            post({
                let store = store.clone();
                move |Path(id): Path<String>| abort_session(store, id)
            }),
        )
        .route(
            // lost-ручка стенда #1288 (динамическая): {"directory": "<dir>"}
            // переводит сессии с этой directory в класс lost (prompt/agent
            // → 404, list скрывает, GET 200); пустая строка — сброс.
            // Включается ПОСЛЕ успешного спавна — начальный промпт не задет.
            "/api/lost",
            post({
                let store = store.clone();
                move |Json(body): Json<Value>| async move {
                    let dir = body["directory"].as_str().unwrap_or_default().to_string();
                    tracing::warn!(event = "mock.lost_set", directory = %dir, "POST /lost");
                    *store.lost_directory.lock().expect("lost") = dir.clone();
                    (StatusCode::OK, Json(json!({ "data": { "lost": dir } }))).into_response()
                }
            }),
        )
}

/// POST /session/{id}/move (uwuwu#3258): перенос сессии в другой каталог
/// — контракт живого исполнителя 2.6.7 (проба среза 0: 204, сессия в
/// листинге нового directory). Мок меняет directory сессии.
pub(super) async fn move_session(store: Arc<Store>, id: String, body: Value) -> Resp {
    let directory = body["directory"]
        .as_str()
        .or(body["destination"]["directory"].as_str())
        .unwrap_or("")
        .to_string();
    let mut sessions = store.sessions.lock().expect("store");
    match sessions.get_mut(&id) {
        Some(s) => {
            // пустой directory (проба манифеста маршрутов) — no-op 204
            s.directory = directory.clone();
            tracing::info!(event = "mock.session_moved", %id, directory, "POST /session/{id}/move");
            (StatusCode::NO_CONTENT, Json(json!({})))
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "status": "404" }))),
    }
}

use super::control::{
    abort_session, age_session, compact_session, model_catalog, set_compaction_marker,
};
use super::listings::{delete_session, get_session, list_sessions, ListQuery};
use super::*;

pub(super) struct RouteCtx {
    pub(super) store: Arc<Store>,
    pub(super) counter: Arc<AtomicU64>,
    pub(super) salt: u32,
    pub(super) mode: String,
    pub(super) step_ms: u64,
    pub(super) mcp_url: String,
    pub(super) mcp_token: String,
}

/// Страница «Войти» гейта — упрощённая копия прод-заглушки Caddy
/// @nologin (живая проба #1160: 200 + text/html на любой GET-путь).
const GATE_HTML: &str = "<!doctype html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
<title>OpenCode — доступ</title></head><body><main><h1>OpenCode</h1>\
<p>Приватный доступ. Нажми, чтобы войти.</p><a href=\"/gate-mock\">Войти</a></main></body></html>";

/// gate-режим: GET-путь — 200 + text/html заглушка (клиент обязан дать
/// Err сниффом, не «успешно пусто»)
pub(super) fn gate_stub() -> Response {
    Html(GATE_HTML).into_response()
}

/// gate-режим: POST-путь — живой гейт отдаёт 405 (allow: GET, HEAD)
/// без content-type и тела; клиент падает статусным чеком, не сниффом
pub(super) fn gate_post_reject() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [("allow", "GET, HEAD")]).into_response()
}

use super::routes_drive::{move_session, routes_command_shell, routes_prompt, routes_special};
use super::routes_mcp::routes_mcp;
use super::routes_session::{routes_message, routes_switch};

pub(super) fn build_router(ctx: RouteCtx) -> Router {
    Router::new()
        .merge(routes_session_crud(&ctx))
        .merge(routes_session_lifecycle(&ctx))
        .merge(routes_session_meta(&ctx))
        .merge(routes_special(&ctx))
        .merge(routes_prompt(&ctx))
        .merge(routes_command_shell(&ctx))
        .merge(routes_switch(&ctx))
        .merge(routes_message(&ctx))
        .merge(routes_mcp(&ctx))
}

fn routes_session_crud(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let counter = ctx.counter.clone();
    let salt = ctx.salt;
    let mode = ctx.mode.clone();
    Router::new()
        .route(
            "/api/session",
            post({
                let store = store.clone();
                let counter = counter.clone();
                let mode = mode.clone();
                move |headers: HeaderMap, Json(body): Json<Value>| {
                    let store = store.clone();
                    let counter = counter.clone();
                    let salt = salt;
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_post_reject();
                        }
                        create_session(store, counter, salt, mode, headers, body)
                            .await
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/api/session",
            get({
                let store = store.clone();
                let mode = mode.clone();
                move |q: Query<ListQuery>| {
                    let store = store.clone();
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_stub();
                        }
                        list_sessions(store, q).await.into_response()
                    }
                }
            }),
        )
}

fn routes_session_lifecycle(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    let mode = ctx.mode.clone();
    Router::new()
        .route(
            "/api/session/{id}",
            get({
                let store = store.clone();
                let mode = mode.clone();
                move |Path(id): Path<String>| {
                    let store = store.clone();
                    let mode = mode.clone();
                    async move {
                        if mode == "gate" {
                            return gate_stub();
                        }
                        get_session(store, id).await.into_response()
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}",
            delete({
                let store = store.clone();
                move |Path(id): Path<String>| async move {
                    delete_session(store, id).await.into_response()
                }
            }),
        )
        .route(
            "/api/session/{id}/abort",
            post({
                let store = store.clone();
                move |Path(id): Path<String>| abort_session(store, id)
            }),
        )
        .route(
            "/api/session/{id}/compact",
            post({
                let store = store.clone();
                move |Path(id): Path<String>| compact_session(store, id)
            }),
        )
        .route(
            // Перенос сессии (uwuwu#3258): девелопер пары переезжает в env батча.
            "/api/session/{id}/move",
            post({
                let store = store.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| move_session(store, id, body)
            }),
        )
}

fn routes_session_meta(ctx: &RouteCtx) -> Router {
    let store = ctx.store.clone();
    Router::new()
        .route(
            "/api/model",
            get({
                let store = store.clone();
                move || model_catalog(store.clone())
            }),
        )
        .route(
            // Стендовая ручка времени (аналог MOCK_VERDICTS/MOCK_PAGE_LIMIT):
            // сдвигает updated_ms сессии назад — idle-контуры (дример #1306,
            // [pipeline] dreamer_idle_ms) проверяются стендом без реальных минут ожидания.
            // Контракта реального опенкода нет — только e2e-фазы.
            "/api/session/{id}/age",
            post({
                let store = store.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| age_session(store, id, body)
            }),
        )
        .route(
            // Компакция-ручка #1857 (динамическая): {"ms": age} — running-
            // компакция возраста age становится свежайшим сообщением хвоста
            // (сталл-гейт компакции видит маркер); {"ms": 0} — снята.
            "/api/session/{id}/compaction",
            post({
                let store = store.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    set_compaction_marker(store, id, body)
                }
            }),
        )
        .route(
            // Терминальный хвост #2793: {"form":"idle_failed"|"assistant_aborted",
            // "ms": age, "error": {...}} — мёртвый/прерванный ход на стенде
            // без реального рестарта serve; {"clear": true} — снят.
            "/api/session/{id}/turn-outcome",
            post({
                let store = store.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| {
                    super::terminal::set_terminal_turn(store, id, body)
                }
            }),
        )
}

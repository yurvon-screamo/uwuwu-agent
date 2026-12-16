use super::*;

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

//! Публичный эндпоинт очереди аналитики `GET /queue/analys/{project_id}`
//! (uwuwu#3250, UC-А1/NFT-А1): без гейта и авторизации, параметр —
//! непрозрачный `public_id` из конфига проекта. Ответ несёт только ID,
//! номера строк в Analys и время; неизвестный ID, имя проекта вместо ID
//! и memory-стенд без доски дают одинаковый 404 — имя проекта не отличить.

use super::http::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use std::sync::Arc;

/// Роутер в состоянии `AppState` — сливается с общим роутером, который
/// ставит состояние один раз (`with_state` в `http::router`).
pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/queue/analys/{project_id}", get(snapshot))
}

async fn snapshot(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
) -> impl IntoResponse {
    let found = match &state.analys_queue {
        Some(usecase) => usecase.snapshot(&project_id).await,
        None => Ok(None),
    };
    // Лог — только код ответа: ни ID в тексте, ни названия проекта.
    match found {
        Ok(Some(queue)) => {
            tracing::info!(
                event = "public.analys_queue",
                status = 200,
                "queue snapshot served"
            );
            (
                StatusCode::OK,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({
                    "project_id": queue.project_id,
                    "generated_at_ms": queue.generated_at_ms,
                    "rows": queue.rows,
                })),
            )
                .into_response()
        }
        result => {
            if let Err(e) = &result {
                tracing::warn!(event = "public.analys_queue_failed", error = %e, "queue snapshot failed");
            }
            (
                StatusCode::NOT_FOUND,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "error": "not_found" })),
            )
                .into_response()
        }
    }
}

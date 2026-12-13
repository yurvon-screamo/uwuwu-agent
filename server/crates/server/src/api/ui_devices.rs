//! REST-обработчики реестра устройств контура (#2415): список с
//! вычисляемым статусом «онлайн», регистрация, правка, жёсткое
//! отключение и heartbeat-контракт (решение владельца 1а).
//! Формы ответов — как у целей: создание/правка `{id}`, удаление
//! `{id, deleted: true}`.

use super::http::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::ui::{err, gate, ok, ui};
use crate::board::fields_devices::{DEVICE_NAME_DUPLICATE, DEVICE_ONLINE_WINDOW_MS};

/// Статус «онлайн» вычисляется сервером из `last_seen_ms` (#2415):
/// метка моложе окна свежести (или в будущем при расхождении часов).
pub(crate) fn device_online(last_seen_ms: i64, now_ms: i64) -> bool {
    now_ms - last_seen_ms <= DEVICE_ONLINE_WINDOW_MS
}

fn duplicate_or_500(e: &dyn std::fmt::Display) -> axum::response::Response {
    let text = e.to_string();
    if text.contains(DEVICE_NAME_DUPLICATE) {
        err(
            StatusCode::CONFLICT,
            "Устройство с таким именем уже подключено.",
        )
    } else {
        err(StatusCode::INTERNAL_SERVER_ERROR, &text)
    }
}

pub(crate) async fn list_devices(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let now_ms = crate::db::now_ms();
    match ui.pg.list_devices().await {
        Ok(rows) => ok(json!({
            "devices": rows.iter().map(|r| json!({
                "id": r.id,
                "name": r.name,
                "spec": r.spec,
                "online": device_online(r.last_seen_ms, now_ms),
                "last_seen_ms": r.last_seen_ms,
            })).collect::<Vec<_>>()
        })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeviceBody {
    name: String,
    spec: String,
}

pub(crate) async fn create_device(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(b): Json<DeviceBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let name = b.name.trim();
    let spec = b.spec.trim();
    if name.is_empty() || spec.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "Имя устройства и конфигурация обязательны.",
        );
    }
    match ui.pg.create_device(name, spec, crate::db::now_ms()).await {
        Ok(id) => ok(json!({ "id": id })),
        Err(e) => duplicate_or_500(&e),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct DevicePatch {
    name: Option<String>,
    spec: Option<String>,
}

pub(crate) async fn edit_device(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(b): Json<DevicePatch>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if b.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "Имя устройства не может быть пустым.",
        );
    }
    if b.spec.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "Конфигурация не может быть пустой.",
        );
    }
    let name = b.name.as_deref().map(str::trim);
    let spec = b.spec.as_deref().map(str::trim);
    match ui.pg.edit_device(id, name, spec).await {
        Ok(true) => ok(json!({ "id": id })),
        Ok(false) => err(StatusCode::NOT_FOUND, &format!("устройство #{id}")),
        Err(e) => duplicate_or_500(&e),
    }
}

pub(crate) async fn delete_device(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    match ui.pg.delete_device(id).await {
        Ok(true) => ok(json!({ "id": id, "deleted": true })),
        Ok(false) => err(StatusCode::NOT_FOUND, &format!("устройство #{id}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub(crate) async fn heartbeat_device(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    let now_ms = crate::db::now_ms();
    match ui.pg.heartbeat_device(id, now_ms).await {
        Ok(Some(last_seen_ms)) => ok(json!({
            "id": id,
            "last_seen_ms": last_seen_ms,
            "online": device_online(last_seen_ms, now_ms),
        })),
        Ok(None) => err(StatusCode::NOT_FOUND, &format!("устройство #{id}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::device_online;
    use crate::board::fields_devices::DEVICE_ONLINE_WINDOW_MS;

    #[test]
    fn online_window_boundaries() {
        let now = 1_800_000_000_000;
        assert!(device_online(now, now), "только что подключено — онлайн");
        assert!(
            device_online(now - DEVICE_ONLINE_WINDOW_MS, now),
            "ровно на границе окна — онлайн"
        );
        assert!(
            !device_online(now - DEVICE_ONLINE_WINDOW_MS - 1, now),
            "старше окна — не в сети"
        );
        assert!(
            device_online(now + 60_000, now),
            "метка в будущем (расхождение часов) — онлайн"
        );
    }
}

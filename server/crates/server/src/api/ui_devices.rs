//! REST-обработчики реестра устройств контура (#2415): список с
//! вычисляемым статусом «онлайн», регистрация, правка, жёсткое
//! отключение и heartbeat-контракт (решение владельца 1а).
//! Формы ответов — как у целей: создание/правка `{id}`, удаление
//! `{id, deleted: true}`.

use super::http::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::ui::{err, gate, ok, ui};
use crate::board::fields_devices::{DEVICE_IN_USE, DEVICE_NAME_DUPLICATE, DEVICE_ONLINE_WINDOW_MS};

/// Статус «онлайн» вычисляется сервером из `last_seen_ms` (#2415):
/// метка моложе окна свежести (или в будущем при расхождении часов).
pub(crate) fn device_online(last_seen_ms: i64, now_ms: i64) -> bool {
    now_ms - last_seen_ms <= DEVICE_ONLINE_WINDOW_MS
}

pub(crate) fn duplicate_or_500(e: &dyn std::fmt::Display) -> axum::response::Response {
    let text = e.to_string();
    if text.contains(DEVICE_NAME_DUPLICATE) {
        err(
            StatusCode::CONFLICT,
            "Устройство с таким именем уже подключено.",
        )
    } else if text.contains(DEVICE_IN_USE) {
        err(
            StatusCode::CONFLICT,
            "Устройство занято: на него завязаны проекты или оно назначено \
             устройством по умолчанию. Сначала переназначьте проекты и дефолт.",
        )
    } else {
        err(StatusCode::INTERNAL_SERVER_ERROR, &text)
    }
}

/// Адрес исполнителя (#2475): пустой — устройство не исполнитель;
/// непустой обязан быть http(s).
pub(crate) fn url_invalid(url: &str) -> bool {
    !url.is_empty() && !url.starts_with("http://") && !url.starts_with("https://")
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
                "url": r.url,
                "is_default": r.is_default,
                "enabled": r.enabled,
                "projects": r.projects,
            })).collect::<Vec<_>>()
        })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeviceBody {
    name: String,
    spec: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    is_default: bool,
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
    let url = b.url.trim();
    if name.is_empty() || spec.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "Имя устройства и конфигурация обязательны.",
        );
    }
    if url_invalid(url) {
        return err(
            StatusCode::BAD_REQUEST,
            "Адрес исполнителя обязан быть http(s) или пустым.",
        );
    }
    match ui
        .pg
        .create_device(name, spec, url, b.is_default, crate::db::now_ms())
        .await
    {
        Ok(id) => ok(json!({ "id": id })),
        Err(e) => duplicate_or_500(&e),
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

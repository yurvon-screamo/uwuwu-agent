//! Правка/удаление/heartbeat устройств (#2415, #2475): вынесено из
//! ui_devices.rs ради гейта размеров; общие хелперы — там же.

use super::http::AppState;
use super::ui::{err, gate, ok, ui};
use super::ui_devices::{device_online, duplicate_or_500, url_invalid};
use crate::board::fields_devices::DeviceEdit;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub(crate) struct DevicePatch {
    name: Option<String>,
    spec: Option<String>,
    url: Option<String>,
    is_default: Option<bool>,
    enabled: Option<bool>,
    /// Полная замена привязок проектов устройства (#2475).
    projects: Option<Vec<String>>,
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
    if b.url.as_deref().is_some_and(url_invalid) {
        return err(
            StatusCode::BAD_REQUEST,
            "Адрес исполнителя обязан быть http(s) или пустым.",
        );
    }
    let edit = DeviceEdit {
        name: b.name.as_deref().map(str::trim),
        spec: b.spec.as_deref().map(str::trim),
        url: b.url.as_deref().map(str::trim),
        is_default: b.is_default,
        enabled: b.enabled,
        projects: b.projects.map(|ps| {
            ps.iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect()
        }),
    };
    match ui.pg.edit_device(id, &edit).await {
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
        Err(e) => duplicate_or_500(&e),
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

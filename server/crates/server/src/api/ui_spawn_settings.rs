//! Карты моделей спавна в реестре (#2475): `GET`/`PATCH
//! /api/spawn-settings` за гейтом куки. Валидация полноты — тот же
//! `SpawnModels::from_config`, что читает бут; битая карта в базу
//! не пишется. Применение — со следующего старта сервера.

use super::http::AppState;
use super::ui::{err, gate, ok, ui};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) async fn get_spawn_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    match ui.pg.get_spawn_settings().await {
        Ok(Some((aliases, assignments))) => ok(json!({
            "aliases": aliases,
            "assignments": assignments,
        })),
        Ok(None) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "spawn_settings: строка не найдена",
        ),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SpawnSettingsBody {
    aliases: HashMap<String, String>,
    assignments: HashMap<String, String>,
}

pub(crate) async fn patch_spawn_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(b): Json<SpawnSettingsBody>,
) -> axum::response::Response {
    if !gate(&state, &headers) {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(ui) = ui(&state) else {
        return err(StatusCode::NOT_FOUND, "ui unavailable in memory mode");
    };
    if let Err(e) = uwuwu_usecase::SpawnModels::from_config(&b.aliases, &b.assignments, "") {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    match ui
        .pg
        .update_spawn_settings(&b.aliases, &b.assignments)
        .await
    {
        Ok(()) => ok(json!({ "ok": true })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

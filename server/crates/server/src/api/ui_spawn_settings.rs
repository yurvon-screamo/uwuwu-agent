//! Карты моделей спавна в реестре (#2475, фолбэки алиасов #2738):
//! `GET`/`PATCH /api/spawn-settings` за гейтом куки. Валидация
//! полноты — тот же `SpawnModels::from_config_with_fallbacks`, что
//! читает бут; битая карта в базу не пишется. Применение — со
//! следующего старта сервера. Значение алиаса на проводе — строка
//! (основная модель) или объект {main, fallback} (untagged: обе
//! формы приняты на входе, объект пишется при заданном фолбэке).

use super::http::AppState;
use super::ui::{err, gate, ok, ui};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum AliasWire {
    Plain(String),
    Full {
        main: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
    },
}

impl AliasWire {
    fn into_parts(self) -> (String, Option<String>) {
        match self {
            AliasWire::Plain(main) => (main, None),
            AliasWire::Full { main, fallback } => (main, fallback),
        }
    }
}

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
        Ok(Some((aliases, fallbacks, assignments))) => {
            let wire: HashMap<String, AliasWire> = aliases
                .iter()
                .map(|(alias, main)| {
                    let value = match fallbacks.get(alias) {
                        Some(fb) => AliasWire::Full {
                            main: main.clone(),
                            fallback: Some(fb.clone()),
                        },
                        None => AliasWire::Plain(main.clone()),
                    };
                    (alias.clone(), value)
                })
                .collect();
            ok(json!({
                "aliases": serde_json::to_value(&wire).unwrap_or(serde_json::Value::Null),
                "assignments": assignments,
            }))
        }
        Ok(None) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "spawn_settings: строка не найдена",
        ),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SpawnSettingsBody {
    aliases: HashMap<String, AliasWire>,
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
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut fallbacks: HashMap<String, String> = HashMap::new();
    for (alias, wire) in b.aliases {
        let (main, fallback) = wire.into_parts();
        aliases.insert(alias.clone(), main);
        if let Some(fb) = fallback {
            fallbacks.insert(alias, fb);
        }
    }
    if let Err(e) = uwuwu_usecase::SpawnModels::from_config_with_fallbacks(
        &aliases,
        &fallbacks,
        &b.assignments,
        "",
    ) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    match ui
        .pg
        .update_spawn_settings(&aliases, &fallbacks, &b.assignments)
        .await
    {
        Ok(()) => ok(json!({ "ok": true })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

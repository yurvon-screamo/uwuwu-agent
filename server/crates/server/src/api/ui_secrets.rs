//! REST-обработчики интерфейса задач (#2507): секреты проекта —
//! список без значений, частичная запись PUT, удаление и явный
//! reveal за гейтом куки. Значения наружу — только reveal вызвавшему.

use super::http::AppState;
use super::ui::{err, gate, ok, ui, UiState};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_domain::{SecretKey, SecretValue};
use uwuwu_usecase::{SecretsUseCase, UsecaseError};

/// Гейт и UI-состояние одним местом: без куки — 401, без UI (memory-
/// стенд) — 404 «ui unavailable», как у вики и кронов.
fn ctx(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Arc<UiState>, Box<axum::response::Response>> {
    if !gate(state, headers) {
        return Err(Box::new(err(StatusCode::UNAUTHORIZED, "unauthorized")));
    }
    ui(state).ok_or_else(|| Box::new(err(StatusCode::NOT_FOUND, "ui unavailable in memory mode")))
}

/// Маппинг ошибок юзкейса в HTTP (#2507): тексты несут project/key,
/// не значение.
fn map_err(e: UsecaseError) -> axum::response::Response {
    let status = match e {
        UsecaseError::SecretUnknownProject(_) | UsecaseError::SecretAbsent(_) => {
            StatusCode::NOT_FOUND
        }
        UsecaseError::SecretBadKey(_) => StatusCode::BAD_REQUEST,
        UsecaseError::SecretsNotConfigured(_) | UsecaseError::SecretsBroken(_) => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    err(status, &e.to_string())
}

fn absent(project: &str, key: &SecretKey) -> axum::response::Response {
    err(
        StatusCode::NOT_FOUND,
        &format!(
            "секрет «{}» в проекте «{project}» отсутствует",
            key.as_str()
        ),
    )
}

pub(crate) async fn list_secrets(
    State(state): State<Arc<AppState>>,
    Path(p): Path<String>,
    headers: HeaderMap,
) -> axum::response::Response {
    let ui = match ctx(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    match ui.secrets.list_entries(&p).await {
        Ok(entries) => ok(json!({
            "project": p,
            "secrets": entries.iter().map(|e| json!({
                "key": e.key.as_str(),
                "description": e.description,
            })).collect::<Vec<_>>()
        })),
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SecretPutBody {
    value: Option<String>,
    description: Option<String>,
}

pub(crate) async fn put_secret(
    State(state): State<Arc<AppState>>,
    Path((p, k)): Path<(String, String)>,
    headers: HeaderMap,
    Json(b): Json<SecretPutBody>,
) -> axum::response::Response {
    let ui = match ctx(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let key = match SecretsUseCase::parse_key(&k) {
        Ok(key) => key,
        Err(e) => return map_err(e),
    };
    if b.value.as_deref() == Some("") {
        return err(
            StatusCode::BAD_REQUEST,
            "пустое значение не пишется: укажите значение или оставьте поле пустым при правке",
        );
    }
    let value = b.value.map(SecretValue::new);
    let existed = match ui
        .secrets
        .put_entry(&p, &key, value.as_ref(), b.description.as_deref())
        .await
    {
        Ok(existed) => existed,
        Err(e) => return map_err(e),
    };
    // Текущее описание после записи — без чтения значения.
    let description = match ui.secrets.list_entries(&p).await {
        Ok(entries) => entries
            .iter()
            .find(|e| e.key == key)
            .and_then(|e| e.description.clone()),
        Err(e) => return map_err(e),
    };
    ok(json!({
        "key": key.as_str(),
        "description": description,
        "existed": existed,
    }))
}

pub(crate) async fn delete_secret(
    State(state): State<Arc<AppState>>,
    Path((p, k)): Path<(String, String)>,
    headers: HeaderMap,
) -> axum::response::Response {
    let ui = match ctx(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let key = match SecretsUseCase::parse_key(&k) {
        Ok(key) => key,
        Err(e) => return map_err(e),
    };
    match ui.secrets.delete(&p, &key).await {
        Ok(true) => ok(json!({ "key": key.as_str(), "deleted": true })),
        Ok(false) => absent(&p, &key),
        Err(e) => map_err(e),
    }
}

pub(crate) async fn reveal_secret(
    State(state): State<Arc<AppState>>,
    Path((p, k)): Path<(String, String)>,
    headers: HeaderMap,
) -> axum::response::Response {
    let ui = match ctx(&state, &headers) {
        Ok(u) => u,
        Err(r) => return *r,
    };
    let key = match SecretsUseCase::parse_key(&k) {
        Ok(key) => key,
        Err(e) => return map_err(e),
    };
    match ui.secrets.get(&p, &key).await {
        Ok(Some(value)) => {
            // Событие показа — только project/key, значение в лог не идёт.
            tracing::info!(
                event = "secrets.ui_reveal",
                project = %p,
                key = %key.as_str(),
                "показ значения секрета в UI"
            );
            (
                StatusCode::OK,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "key": key.as_str(), "value": value.as_str() })),
            )
                .into_response()
        }
        Ok(None) => absent(&p, &key),
        Err(e) => map_err(e),
    }
}

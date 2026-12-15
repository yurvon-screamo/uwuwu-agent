//! Управление OAuth-подключениями из общего UI (#2375): список,
//! регистрация, удаление за кукой гейта (`gate_ok`, NFT-1).
//! Регистрация — тот же серверный DCR-путь, что и публичный
//! `POST /register` (политика, кап и свип остаются библиотечными
//! и сторными), но отказ библиотеки переводится в человеческий
//! текст таблицы плана; 401 публичной регистрации здесь не
//! отдаётся никогда — 401 только гейт куки.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use oauth_as::{ClientId, ClientMetadata, RegistrationFailure, Storage};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use super::super::http::{gate_ok, AppState};
use crate::config::OAUTH_CLIENT_CAP;

/// Проекция строки реестра в DTO списка (#2375): без секретов —
/// полей `auth` и `registration` клиента здесь нет по построению.
#[derive(Debug, Serialize)]
struct ConnectionDto {
    client_id: String,
    name: String,
    redirect_uris: Vec<String>,
    allowed_scopes: Vec<String>,
    default_scopes: Vec<String>,
    grant_types: Vec<String>,
    authorized: bool,
    paused: bool,
    updated_ms: u64,
}

fn scope_tokens(set: &oauth_as::ScopeSet) -> Vec<String> {
    set.iter().map(|s| s.as_str().to_string()).collect()
}

fn to_dto(row: &super::file::ClientRow) -> ConnectionDto {
    ConnectionDto {
        client_id: row.client.client_id.as_str().to_string(),
        name: row.client.name.clone().unwrap_or_default(),
        redirect_uris: row.client.redirect_uris.clone(),
        allowed_scopes: scope_tokens(&row.client.allowed_scopes),
        default_scopes: scope_tokens(&row.client.default_scopes),
        grant_types: row
            .client
            .grant_types
            .iter()
            .map(|g| g.as_str().to_string())
            .collect(),
        authorized: row.authorized,
        paused: row.paused,
        updated_ms: row.updated_ms,
    }
}

fn err_response(status: StatusCode, text: &str) -> Response {
    (status, Json(serde_json::json!({ "error": text }))).into_response()
}

/// None — гейт пройден; Some — готовый 401-ответ (Box-возврат
/// не нужен: Option не триггерит clippy::result_large_err).
fn gate(state: &AppState, headers: &HeaderMap) -> Option<Response> {
    if gate_ok(state, headers) {
        None
    } else {
        Some(err_response(StatusCode::UNAUTHORIZED, "unauthorized"))
    }
}

fn oauth_server(
    state: &AppState,
) -> Result<Arc<oauth_as::AuthorizationServer<super::FileClientStore>>, Box<Response>> {
    state
        .oauth
        .clone()
        .ok_or_else(|| Box::new(err_response(StatusCode::NOT_FOUND, "oauth unavailable")))
}

/// GET /api/oauth-clients: все подключения без секретов.
async fn list_connections(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Some(r) = gate(&state, &headers) {
        return r;
    }
    let server = match oauth_server(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match server.store().list_clients().await {
        Ok(rows) => {
            let clients: Vec<_> = rows.iter().map(to_dto).collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "clients": clients })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::error!(event = "oauth.admin_list_failed", error = %e);
            err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Список подключений временно недоступен.",
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct RegisterBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    scopes: Option<String>,
}

/// Человеческий текст отказа метаданных по коду библиотеки (#2375):
/// описание библиотеки — правило, не значение, его можно показать.
fn invalid_text(err: &oauth_as::RegistrationErrorResponse) -> String {
    let detail = err
        .error_description
        .as_deref()
        .map(|d| format!(" ({d})"))
        .unwrap_or_default();
    match err.error.as_str() {
        "invalid_redirect_uri" => format!("Недопустимый адрес переадресации{detail}."),
        "invalid_client_metadata" => {
            format!("Недопустимые параметры подключения{detail}. Проверьте адрес и скоупы.")
        }
        "invalid_software_statement" => "Сервер не принимает software statement.".into(),
        _ => format!("Параметры подключения недопустимы{detail}."),
    }
}

const POLICY_TEXT: &str =
    "Адрес переадресации не проходит политику сервера: разрешены https, loopback и известные приложения.";
const CAP_TEXT: &str = "Достигнут предел подключений (100). Удалите старое подключение.";

/// Точное равенство константе стора, не подстрока (#2375 ревью):
/// чужие сообщения со вхождением cap капом не считаются.
fn is_cap_error(e: &oauth_as::StorageError) -> bool {
    // Публичное поле, не Display: Display добавляет префикс
    // «storage error: » и равенство по строке отображения не сойдётся.
    e.0 == super::store_impl::CAP_MESSAGE
}

/// POST /api/oauth-clients: регистрация новым подключением
/// серверным DCR-путём. Ветка капа: пре-чек длины списка до
/// вызова регистрации (#2375, остаток ревью плана) плюс матч
/// текста ошибки стора при гонке пре-чек/запись.
async fn register_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    // Тело разбирается вручную после гейта (#2375 ревью): экстрактор
    // Json отрабатывал до обработчика и отдавал 422 без куки вместо
    // обещанных таблицей 401 на всех маршрутах.
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Some(r) = gate(&state, &headers) {
        return r;
    }
    let body: RegisterBody = match serde_json::from_slice(&body_bytes) {
        Ok(b) => b,
        Err(_) => return err_response(StatusCode::BAD_REQUEST, "Некорректное тело запроса."),
    };
    let server = match oauth_server(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    let redirect_uris: Vec<String> = body
        .redirect_uris
        .iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .collect();
    if redirect_uris.is_empty() {
        return err_response(
            StatusCode::BAD_REQUEST,
            "Нужен хотя бы один адрес переадресации.",
        );
    }
    // Пре-чек капа: длина списка из стора до регистрации.
    match server.store().list_clients().await {
        Ok(rows) if rows.len() >= OAUTH_CLIENT_CAP => {
            return err_response(StatusCode::CONFLICT, CAP_TEXT);
        }
        Ok(_) => {}
        Err(e) => {
            tracing::error!(event = "oauth.admin_list_failed", error = %e);
            return err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Регистрация не выполнена, попробуйте ещё раз.",
            );
        }
    }
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let scope = body
        .scopes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let metadata = ClientMetadata {
        redirect_uris,
        token_endpoint_auth_method: None,
        grant_types: Some(vec![
            "authorization_code".to_string(),
            "refresh_token".to_string(),
        ]),
        response_types: Some(vec!["code".to_string()]),
        client_name: name,
        scope,
        software_statement: None,
    };
    match server.register_dynamic_client(&metadata, None).await {
        Ok(info) => {
            let value = serde_json::to_value(&info).unwrap_or(serde_json::json!({}));
            (StatusCode::CREATED, Json(value)).into_response()
        }
        Err(RegistrationFailure::Unauthorized) => {
            err_response(StatusCode::BAD_REQUEST, POLICY_TEXT)
        }
        Err(RegistrationFailure::Invalid(e)) => {
            err_response(StatusCode::BAD_REQUEST, &invalid_text(&e))
        }
        Err(RegistrationFailure::Disabled) => {
            err_response(StatusCode::NOT_FOUND, "oauth unavailable")
        }
        Err(other) if matches!(other, RegistrationFailure::Storage(_)) => {
            let RegistrationFailure::Storage(e) = other else {
                unreachable!()
            };
            if is_cap_error(&e) {
                err_response(StatusCode::CONFLICT, CAP_TEXT)
            } else {
                tracing::error!(event = "oauth.admin_register_failed", error = %e);
                err_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Регистрация не выполнена, попробуйте ещё раз.",
                )
            }
        }
        Err(_) => err_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Регистрация не выполнена, попробуйте ещё раз.",
        ),
    }
}

/// DELETE /api/oauth-clients/{client_id}: удаление разом —
/// реестр, память и токены (существующий метод стора).
async fn delete_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(client_id): Path<String>,
) -> Response {
    if let Some(r) = gate(&state, &headers) {
        return r;
    }
    let server = match oauth_server(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    let rows = match server.store().list_clients().await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(event = "oauth.admin_list_failed", error = %e);
            return err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Удаление не выполнено, попробуйте ещё раз.",
            );
        }
    };
    if !rows
        .iter()
        .any(|r| r.client.client_id.as_str() == client_id)
    {
        return err_response(StatusCode::NOT_FOUND, "Подключение не найдено.");
    }
    let now = std::time::SystemTime::now();
    let window = oauth_as::store::RevocationWindow {
        recorded_at: now,
        until: now,
    };
    match server
        .store()
        .delete_client(&ClientId::new(&client_id), window)
        .await
    {
        Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Ok(false) => err_response(StatusCode::NOT_FOUND, "Подключение не найдено."),
        Err(e) => {
            tracing::error!(event = "oauth.admin_delete_failed", error = %e);
            err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Удаление не выполнено, попробуйте ещё раз.",
            )
        }
    }
}

/// Тело PATCH (#2531 S5): правимы только paused/name/scopes.
/// Разбор вручную (как регистрация): гейт срабатывает до тела, а
/// чужие ключи (client_id, секрет, endpoints) — честный 400.
#[derive(Debug, Deserialize)]
struct PatchBody {
    #[serde(default)]
    paused: Option<bool>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
}

/// PATCH /api/oauth-clients/{client_id}: пауза, имя, scope тем же
/// гейтом, что GET/POST/DELETE. Ответ — обновлённая строка списка.
async fn patch_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(client_id): Path<String>,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Some(r) = gate(&state, &headers) {
        return r;
    }
    let (paused, name, scopes) = match parse_patch_body(&body_bytes) {
        Ok(parts) => parts,
        Err(r) => return *r,
    };
    let server = match oauth_server(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match server
        .store()
        .patch_client(&client_id, paused, name, scopes)
        .await
    {
        Ok(Some(row)) => (StatusCode::OK, Json(serde_json::json!(to_dto(&row)))).into_response(),
        Ok(None) => err_response(StatusCode::NOT_FOUND, "Подключение не найдено."),
        Err(e) => {
            tracing::error!(event = "oauth.admin_patch_failed", error = %e);
            err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Правка не выполнена, попробуйте ещё раз.",
            )
        }
    }
}

/// Части разобранного тела PATCH (#2531 S5).
type PatchParts = (Option<bool>, Option<String>, Option<oauth_as::ScopeSet>);

/// Разбор тела PATCH (#2531 S5): только paused/name/scopes; чужие
/// ключи (client_id/секрет/endpoints) и пустое тело — 400.
/// Ошибка — Box<Response>: размер Err-варианта не триггерит
/// clippy::result_large_err (паттерн gate()).
fn parse_patch_body(body_bytes: &[u8]) -> Result<PatchParts, Box<Response>> {
    let bad = |text: &str| Box::new(err_response(StatusCode::BAD_REQUEST, text));
    let raw: serde_json::Value =
        serde_json::from_slice(body_bytes).map_err(|_| bad("Некорректное тело запроса."))?;
    let obj = raw
        .as_object()
        .ok_or_else(|| bad("Некорректное тело запроса."))?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "paused" | "name" | "scopes"))
    {
        return Err(bad("Править можно только паузу, имя и доступы."));
    }
    if obj.is_empty() {
        return Err(bad("Нечего менять: укажите паузу, имя или доступы."));
    }
    let body: PatchBody =
        serde_json::from_value(raw).map_err(|_| bad("Некорректное тело запроса."))?;
    let name = match body.name.as_deref().map(str::trim) {
        Some("") => return Err(bad("Имя не может быть пустым.")),
        Some(n) => Some(n.to_string()),
        None => None,
    };
    let scopes = match &body.scopes {
        Some(tokens) => {
            let tokens: Vec<String> = tokens
                .iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if tokens.is_empty() {
                return Err(bad("Нужен хотя бы один скоуп."));
            }
            Some(
                oauth_as::ScopeSet::from_tokens(tokens.iter())
                    .map_err(|_| bad("Недопустимые скоупы. Проверьте доступы."))?,
            )
        }
        None => None,
    };
    Ok((body.paused, name, scopes))
}

pub fn router(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/oauth-clients",
            get(list_connections).post(register_connection),
        )
        .route(
            "/api/oauth-clients/{client_id}",
            axum::routing::delete(delete_connection).patch(patch_connection),
        )
        .with_state(state)
}

#[cfg(test)]
#[path = "admin_tests.rs"]
mod tests;

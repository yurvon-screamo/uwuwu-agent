//! Метаданные OAuth (#1814): PRM и урезанный AS-документ хоста.

use super::HostState;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

/// PRM (RFC 9728): ресурс + его AS. Корень и суффикс — один документ.
pub async fn prm(State(state): State<Arc<HostState>>) -> Response {
    let mut doc = oauth_as::resource_metadata::ProtectedResourceConfig::new(
        state.resource.clone(),
        state.issuer.clone(),
    );
    doc.scopes_supported = Some(vec![crate::config::OAUTH_SCOPE_MCP.to_string()]);
    let meta = oauth_as::resource_metadata::ProtectedResourceMetadata::from_config(&doc);
    axum::Json(meta).into_response()
}

/// AS-метаданные хоста: `server.metadata()` минус ровно три записи —
/// поле девайс-эндпоинта и оба лишних гранта. Реклама = обслуживание.
pub async fn as_metadata(State(state): State<Arc<HostState>>) -> Response {
    let meta = state.server.metadata();
    let mut value = serde_json::to_value(&meta).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("device_authorization_endpoint");
        if let Some(grants) = obj
            .get_mut("grant_types_supported")
            .and_then(|g| g.as_array_mut())
        {
            grants.retain(|g| {
                g.as_str()
                    .is_some_and(|s| s == "authorization_code" || s == "refresh_token")
            });
        }
    }
    axum::Json(value).into_response()
}

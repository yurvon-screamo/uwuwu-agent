//! In-process гейт /mcp (#1814): интроспекция OAuth-токена без HTTP.

use super::store::FileClientStore;
use oauth_as::AuthorizationServer;
use std::sync::Arc;

/// Вердикт гейта одной строкой — для логов MCP-пути без тел.
#[derive(Debug)]
pub enum OauthVerdict {
    Authorized,
    Unauthorized,
    InsufficientScope,
}

pub fn verdict_label(v: &OauthVerdict) -> &'static str {
    match v {
        OauthVerdict::Authorized => "oauth",
        OauthVerdict::Unauthorized => "oauth-denied",
        OauthVerdict::InsufficientScope => "oauth-scope",
    }
}

pub struct OauthGate {
    server: Arc<AuthorizationServer<FileClientStore>>,
    resource: String,
    metadata_url: String,
}

impl OauthGate {
    pub fn new(
        server: Arc<AuthorizationServer<FileClientStore>>,
        resource: String,
        metadata_url: String,
    ) -> Self {
        Self {
            server,
            resource,
            metadata_url,
        }
    }

    /// Доступ к AS для тестов: прямой `put_client` custom-регистраций.
    #[cfg(test)]
    pub fn auth_server(&self) -> &AuthorizationServer<FileClientStore> {
        &self.server
    }

    pub async fn authorize(&self, token: &str) -> OauthVerdict {
        let rec = match self.server.introspect(token).await {
            Ok(Some(rec)) => rec,
            _ => return OauthVerdict::Unauthorized,
        };
        if !rec.resource.iter().any(|r| r == &self.resource) {
            return OauthVerdict::Unauthorized;
        }
        if rec.scope.contains(crate::config::OAUTH_SCOPE_MCP) {
            OauthVerdict::Authorized
        } else {
            OauthVerdict::InsufficientScope
        }
    }

    /// Challenge для 401: прежний JSON-RPC-конверт плюс заголовок.
    pub fn unauthorized_header(&self) -> String {
        format!(
            "Bearer resource_metadata=\"{}\", scope=\"{}\"",
            self.metadata_url,
            crate::config::OAUTH_SCOPE_MCP,
        )
    }

    /// Challenge для 403: та же мета, плюс причина.
    pub fn scope_header(&self) -> String {
        format!(
            "Bearer error=\"insufficient_scope\", scope=\"{}\", resource_metadata=\"{}\"",
            crate::config::OAUTH_SCOPE_MCP,
            self.metadata_url,
        )
    }
}

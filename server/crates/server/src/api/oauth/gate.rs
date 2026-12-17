//! In-process гейт /mcp (#1814): интроспекция OAuth-токена без HTTP.

use super::store::FileClientStore;
use oauth_as::AuthorizationServer;
use std::sync::Arc;

/// Вердикт гейта одной строкой — для логов MCP-пути без тел.
#[derive(Debug)]
pub enum OauthVerdict {
    /// Доступ разрешён; строка — снимок имени OAuth-клиента (#2605):
    /// имя регистрацией (пауза имя не прячет), пустое — `client_id`.
    Authorized(String),
    Unauthorized,
    InsufficientScope,
}

pub fn verdict_label(v: &OauthVerdict) -> &'static str {
    match v {
        OauthVerdict::Authorized(_) => "oauth",
        OauthVerdict::Unauthorized => "oauth-denied",
        OauthVerdict::InsufficientScope => "oauth-scope",
    }
}

/// Потолок снимка имени автора (#2605): имя клиента в подписи
/// комментария длиннее 64 символов обрезается при записи.
pub const OAUTH_AUTHOR_REF_MAX: usize = 64;

/// Санитизация снимка имени: трим, управляющие символы вырезаны,
/// длина ограничена `OAUTH_AUTHOR_REF_MAX`; пустое — `client_id`.
pub fn oauth_author_snapshot(name: Option<&str>, client_id: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(OAUTH_AUTHOR_REF_MAX)
            .collect()
    };
    let from_name = name.map(clean).unwrap_or_default();
    if !from_name.is_empty() {
        return from_name;
    }
    let from_id = clean(client_id);
    if !from_id.is_empty() {
        return from_id;
    }
    "oauth-client".to_string()
}

pub struct OauthGate {
    server: Arc<AuthorizationServer<FileClientStore>>,
    resource: String,
    metadata_url: String,
    /// Снимки фабричных клиентов (#2682 UC-148): прямой пост такого
    /// клиента без валидного `session` отклоняется на записи.
    factory_actor_refs: Vec<String>,
}

impl OauthGate {
    pub fn new(
        server: Arc<AuthorizationServer<FileClientStore>>,
        resource: String,
        metadata_url: String,
        factory_actor_refs: Vec<String>,
    ) -> Self {
        Self {
            server,
            resource,
            metadata_url,
            factory_actor_refs: factory_actor_refs
                .into_iter()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect(),
        }
    }

    /// Клиент поименован фабричным в конфиге (#2682): снимок автора
    /// транспорта сверяется со списком как есть.
    pub fn is_factory_actor(&self, snapshot: &str) -> bool {
        self.factory_actor_refs.iter().any(|r| r == snapshot.trim())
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
        if !rec.scope.contains(crate::config::OAUTH_SCOPE_MCP) {
            return OauthVerdict::InsufficientScope;
        }
        // #2605: личность клиента едет с вердиктом — снимок имени
        // читается регистрацией из стора (протокольный get_client
        // паузу фильтрует, имя здесь нужно и у паузы); ошибка стора
        // не отменяет авторизацию — фолбэк на client_id.
        let client_id = rec.client_id.as_str().to_string();
        let registered_name = self
            .server
            .store()
            .list_clients()
            .await
            .ok()
            .and_then(|rows| {
                rows.into_iter()
                    .find(|r| r.client.client_id.as_str() == client_id.as_str())
            })
            .and_then(|row| row.client.name);
        OauthVerdict::Authorized(oauth_author_snapshot(
            registered_name.as_deref(),
            &client_id,
        ))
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

#[cfg(test)]
mod tests {
    use super::{oauth_author_snapshot, OAUTH_AUTHOR_REF_MAX};

    #[test]
    fn snapshot_sanitizes_and_falls_back_to_client_id() {
        assert_eq!(oauth_author_snapshot(Some("  Grok  "), "cid"), "Grok");
        assert_eq!(oauth_author_snapshot(Some(""), "cid-1"), "cid-1");
        assert_eq!(oauth_author_snapshot(None, "cid-2"), "cid-2");
        assert_eq!(
            oauth_author_snapshot(Some("a\u{1}b\nc"), "cid"),
            "abc",
            "управляющие символы вырезаны"
        );
        let long = "x".repeat(OAUTH_AUTHOR_REF_MAX + 20);
        assert_eq!(
            oauth_author_snapshot(Some(&long), "cid").chars().count(),
            OAUTH_AUTHOR_REF_MAX
        );
        assert_eq!(
            oauth_author_snapshot(Some(" \u{1} "), "cid-3"),
            "cid-3",
            "пустое после санитизации — client_id"
        );
    }
}

//! OAuth 2.1 для MCP-клиентов (#1814): authorization server на
//! `oauth-as` в том же бинарнике. DCR с allowlist-политикой «всё или
//! ничего», вход владельца по паролю, согласие с one-shot одобрением.
//! Клиенты — файл, коды/токены — память; рестарт токены инвалидирует.

mod pages;
mod policy;
mod routes;
mod store;

#[cfg(test)]
mod support;
#[cfg(test)]
mod tests_config;
#[cfg(test)]
mod tests_flow;
#[cfg(test)]
mod tests_register;

pub use store::FileClientStore;

use oauth_as::{
    AuthorizationServer, GrantType, RegistrationConfig, ScopeSet, ServerConfig, Storage,
};
use policy::AllowlistPolicy;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Точный allowlist из плана: https + loopback + Grok-callback.
/// Больше ничего сюда не добавлять без задачи и записи в план.
pub const CURSOR_CALLBACK: &str = "cursor://anysphere.cursor-mcp/oauth/callback";

/// Вердикт гейта /mcp для OAuth-токена.
pub enum OauthVerdict {
    Authorized,
    Unauthorized,
    InsufficientScope,
}

/// In-process гейт /mcp: интроспекция без HTTP.
pub struct OauthGate {
    server: Arc<AuthorizationServer<FileClientStore>>,
    resource: String,
    metadata_url: String,
}

impl OauthGate {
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

/// Строка сессии владельца: CSRF формы, one-shot одобрения.
struct SessionRow {
    csrf: Option<String>,
    approvals: Vec<(String, bool)>,
}

/// Сессии и pre-login nonce: общее между резолверами адаптера и роутами.
struct Sessions {
    map: Mutex<HashMap<String, SessionRow>>,
    nonces: Mutex<HashMap<String, u64>>,
}

/// Состояние хоста для axum-роутов.
pub struct HostState {
    service: oauth_as::http::AuthorizationService<FileClientStore, oauth_as::server::SystemClock>,
    server: Arc<AuthorizationServer<FileClientStore>>,
    sessions: Arc<Sessions>,
    password_hash: [u8; 32],
    login_limiter: IpLimiter,
    register_limiter: IpLimiter,
    issuer: String,
    resource: String,
    default_scope: String,
    clock: Arc<dyn uwuwu_usecase::Clock>,
}

/// Фиксированное окно на IP: N попыток за окно, иначе 429 + Retry-After.
struct IpLimiter {
    hits: Mutex<HashMap<String, (u64, u32)>>,
    limit: u32,
    window_ms: u64,
    clock: Arc<dyn uwuwu_usecase::Clock>,
}

impl IpLimiter {
    fn check(&self, ip: &str) -> Result<(), u64> {
        let now = self.clock.now_ms();
        let mut hits = self.hits.lock().expect("oauth limiter lock");
        let entry = hits.entry(ip.to_string()).or_insert((now, 0));
        if now.saturating_sub(entry.0) > self.window_ms {
            *entry = (now, 0);
        }
        entry.1 += 1;
        if entry.1 > self.limit {
            let left_ms = self.window_ms.saturating_sub(now.saturating_sub(entry.0));
            Err(left_ms.div_ceil(1000).max(1))
        } else {
            Ok(())
        }
    }
}

struct TracingSink;

impl oauth_as::EventSink for TracingSink {
    fn on_event(&self, event: oauth_as::Event<'_>) {
        match event {
            oauth_as::Event::RefreshTokenReuseDetected { .. }
            | oauth_as::Event::AuthorizationCodeReplayDetected { .. } => {
                tracing::error!(event = "oauth.compromise", "компрометация: отзыв выполнен")
            }
            oauth_as::Event::TokenIssued { client_id, .. } => {
                tracing::info!(event = "oauth.token_issued", client = %client_id, "токен выдан")
            }
            other => tracing::debug!(event = "oauth.event", detail = ?other, "событие AS"),
        }
    }
}

/// Сборка OAuth-контура: громкие ошибки — только конфиг/секреты.
pub async fn build_oauth(
    cfg: &crate::config::OauthCfg,
    password: &str,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    state_file: &std::path::Path,
) -> Result<(axum::Router, Arc<OauthGate>), String> {
    use sha2::Digest;
    let store = FileClientStore::new(
        state_file.with_file_name("oauth-clients.json"),
        cfg.scopes.clone(),
        cfg.client_ttl_days,
        crate::config::OAUTH_CLIENT_CAP,
        clock.clone(),
    );
    store.bootstrap().await;
    let mut server_cfg = ServerConfig::new(cfg.issuer.clone(), format!("{}/device", cfg.issuer));
    let mut reg = RegistrationConfig::new();
    reg.allowed_grant_types = vec![GrantType::AuthorizationCode, GrantType::RefreshToken];
    reg.allowed_scopes = ScopeSet::from_tokens(cfg.scopes.iter())
        .map_err(|e| format!("[oauth] scopes не парсятся: {e:?}"))?;
    reg.management_enabled = false;
    server_cfg.registration = Some(Box::new(reg));
    server_cfg.scopes_supported = Some(cfg.scopes.clone());
    let resource_box: Box<str> = cfg.resource.clone().into();
    server_cfg.allowed_resources = Some(vec![resource_box].into_boxed_slice());
    let server = Arc::new(
        AuthorizationServer::new(server_cfg, store)
            .with_event_sink(Box::new(TracingSink))
            .with_registration_policy(Box::new(AllowlistPolicy::new(vec![
                CURSOR_CALLBACK.to_string()
            ]))),
    );
    let sessions = Arc::new(Sessions {
        map: Mutex::new(HashMap::new()),
        nonces: Mutex::new(HashMap::new()),
    });
    let mut hasher = sha2::Sha256::new();
    hasher.update(password.as_bytes());
    let password_hash: [u8; 32] = hasher.finalize().into();
    let metadata_url = format!(
        "{}/.well-known/oauth-protected-resource",
        cfg.issuer.trim_end_matches('/')
    );
    let host_for_subject = sessions.clone();
    let host_for_approval = sessions.clone();
    let default_scope = cfg.scopes.join(" ");
    let host_for_page = default_scope.clone();
    let service = oauth_as::http::ServiceBuilder::new(server.clone())
        .with_subject_resolver(move |headers| {
            let sid = routes::cookie(headers, routes::SESSION_COOKIE)?;
            host_for_subject
                .map
                .lock()
                .expect("oauth session lock")
                .get(&sid)
                .map(|_| "owner".to_string())
        })
        .with_approval_resolver(move |req| {
            routes::approval_decision(&host_for_approval, &host_for_page, req)
        })
        .build()
        .map_err(|e| format!("oauth service: {e:?}"))?;
    let host = Arc::new(HostState {
        service,
        server: server.clone(),
        sessions,
        password_hash,
        login_limiter: IpLimiter {
            hits: Mutex::new(HashMap::new()),
            limit: cfg.login_limit,
            window_ms: cfg.login_window_min.saturating_mul(60_000),
            clock: clock.clone(),
        },
        register_limiter: IpLimiter {
            hits: Mutex::new(HashMap::new()),
            limit: cfg.register_limit,
            window_ms: cfg.register_window_min.saturating_mul(60_000),
            clock: clock.clone(),
        },
        issuer: cfg.issuer.clone(),
        resource: cfg.resource.clone(),
        default_scope,
        clock: clock.clone(),
    });
    spawn_sweeper(server.clone());
    let gate = Arc::new(OauthGate {
        server,
        resource: cfg.resource.clone(),
        metadata_url,
    });
    Ok((routes::oauth_router(host), gate))
}

/// Sweeper библиотеки: без него store растёт по воле атакующего
/// (device-эндпоинт без кредов). Ошибка — лог и повтор через минуту.
fn spawn_sweeper(server: Arc<AuthorizationServer<FileClientStore>>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            ticker.tick().await;
            let now = std::time::UNIX_EPOCH
                + std::time::Duration::from_millis(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                );
            if let Err(e) = server.store().sweep_expired(now).await {
                tracing::warn!(event = "oauth.sweep_failed", error = %e, "повтор через минуту");
            }
        }
    });
}

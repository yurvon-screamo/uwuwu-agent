//! OAuth 2.1 для MCP-клиентов (#1814): authorization server на
//! `oauth-as` в том же бинарнике. DCR с allowlist-политикой «всё или
//! ничего», вход владельца по паролю, согласие с one-shot одобрением.
//! Клиенты — файл, токены — redb поверх памяти (#2350); коды — память,
//! рестарт их инвалидирует.

mod admin;
mod file;
mod gate;
mod limit;
mod pages;
mod policy;
mod redb_tokens;
pub(crate) mod routes;
mod service;
mod sessions;
mod store;
mod store_impl;
mod token_mirror;

pub use admin::router as admin_router;
pub use gate::{verdict_label, OauthGate, OauthVerdict};
pub use store::FileClientStore;

/// Точный allowlist из плана: https + loopback + Grok-callback.
/// Больше ничего сюда не добавлять без задачи и записи в план.
pub const CURSOR_CALLBACK: &str = "cursor://anysphere.cursor-mcp/oauth/callback";

#[cfg(test)]
pub(crate) mod support;
#[cfg(test)]
mod tests_config;
#[cfg(test)]
mod tests_flow;
#[cfg(test)]
mod tests_register;
#[cfg(test)]
mod tests_store;
#[cfg(test)]
mod tests_tokens;

pub(crate) use limit::IpLimiter;
use oauth_as::{AuthorizationServer, GrantType, RegistrationConfig, ScopeSet, ServerConfig};
use policy::AllowlistPolicy;
use sessions::Sessions;
use std::sync::Arc;

/// Запросы всего OAuth-роутера тоже лимитируются — иначе
/// неаутентифицированный GET-нагон раздувает nonce-карту.
pub const OAUTH_LIMIT: u32 = 120;
pub const OAUTH_WINDOW_MIN: u64 = 15;

/// Состояние хоста для axum-роутов.
pub struct HostState {
    pub service:
        oauth_as::http::AuthorizationService<FileClientStore, oauth_as::server::SystemClock>,
    pub server: Arc<AuthorizationServer<FileClientStore>>,
    pub sessions: Arc<Sessions>,
    pub password_hash: [u8; 32],
    pub login_limiter: IpLimiter,
    pub register_limiter: IpLimiter,
    pub oauth_limiter: IpLimiter,
    pub issuer: String,
    pub resource: String,
    pub default_scope: String,
    pub clock: Arc<dyn uwuwu_usecase::Clock>,
}

/// #2682: видимость молчаливого выпадения имени фабричного клиента
/// из списка обязательна на старте (S5-критерий деплоя) — пустой
/// список строку не печатает.
fn log_factory_clients(refs: &[String]) {
    if refs.is_empty() {
        return;
    }
    tracing::info!(
        event = "oauth.factory_clients",
        refs = %refs.join(","),
        "Фабричные OAuth-клиенты: прямой пост без session отклоняется (#2682)"
    );
}

/// Сборка OAuth-контура: громкие ошибки — только конфиг/секреты.
pub async fn build_oauth(
    cfg: &crate::config::OauthCfg,
    password: &str,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    state_file: &std::path::Path,
) -> Result<
    (
        axum::Router,
        Arc<OauthGate>,
        Arc<AuthorizationServer<FileClientStore>>,
    ),
    String,
> {
    if password.is_empty() {
        return Err("oauth: пустой пароль владельца (секрет обязателен)".to_string());
    }
    use sha2::Digest;
    let store = FileClientStore::new(
        state_file.with_file_name("oauth-clients.json"),
        cfg.scopes.clone(),
        cfg.client_ttl_days,
        crate::config::OAUTH_CLIENT_CAP,
        clock.clone(),
    )
    .map_err(|e| format!("oauth store open: {e}"))?;
    store
        .bootstrap()
        .await
        .map_err(|e| format!("oauth store: {e}"))?;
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
            .with_event_sink(Box::new(service::TracingSink))
            .with_registration_policy(Box::new(AllowlistPolicy::new(policy::grok_exact()))),
    );
    let sessions = Arc::new(Sessions::new());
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
    let service = oauth_as::http::ServiceBuilder::new(server.clone())
        .with_subject_resolver(move |headers| {
            let sid = routes::helpers::cookie(headers, routes::SESSION_COOKIE)?;
            host_for_subject.with_map(|map| map.get(&sid).map(|_| "owner".to_string()))
        })
        .with_approval_resolver(move |req| routes::approval_decision(&host_for_approval, req))
        .build()
        .map_err(|e| format!("oauth service: {e:?}"))?;
    let host = Arc::new(HostState {
        service,
        server: server.clone(),
        sessions,
        password_hash,
        login_limiter: IpLimiter::new(
            cfg.login_limit,
            cfg.login_window_min.saturating_mul(60_000),
            clock.clone(),
        ),
        register_limiter: IpLimiter::new(
            cfg.register_limit,
            cfg.register_window_min.saturating_mul(60_000),
            clock.clone(),
        ),
        oauth_limiter: IpLimiter::new(
            OAUTH_LIMIT,
            OAUTH_WINDOW_MIN.saturating_mul(60_000),
            clock.clone(),
        ),
        issuer: cfg.issuer.clone(),
        resource: cfg.resource.clone(),
        default_scope,
        clock: clock.clone(),
    });
    service::spawn_sweeper(server.clone());
    let for_admin = server.clone();
    log_factory_clients(&cfg.factory_actor_refs);
    let gate = Arc::new(OauthGate::new(
        server,
        cfg.resource.clone(),
        metadata_url,
        cfg.factory_actor_refs.clone(),
    ));
    Ok((routes::oauth_router(host), gate, for_admin))
}

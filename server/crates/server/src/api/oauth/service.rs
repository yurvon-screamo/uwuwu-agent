//! Фоновые обязательства OAuth (#1814): аудит-события и свипер
//! протухших кодов/токенов/цепочек refresh в памяти.

use super::store::FileClientStore;
use oauth_as::{AuthorizationServer, Storage};
use std::sync::Arc;

pub struct TracingSink;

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

/// Sweeper библиотеки: коды/токены/цепочки refresh живут только в памяти
/// и должны умирать по TTL; без свипа рост ограничен лишь рестартом.
/// Device-эндпоинт погашен 404, но свипер нужен и без него.
pub fn spawn_sweeper(server: Arc<AuthorizationServer<FileClientStore>>) {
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

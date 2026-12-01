//! Постоянные DCR-регистрации (#1814): обёртка над `MemoryStorage`.
//! Четыре клиентских метода — в `/data/oauth-clients.json`, остальное —
//! делегат в память. Инвариант: файл и память меняются под одним
//! tokio-локом (read → modify → save); битый файл — улика + громкий
//! отказ старта, не тихий сброс.

use super::file::{read_clients, save_clients, ClientRow};
use oauth_as::{store::MemoryStorage, Client, ClientId, Storage, StorageError};
use std::path::PathBuf;
use std::sync::Arc;

/// Хранилище регистраций: клиенты — файл, коды/токены — память.
pub struct FileClientStore {
    inner: MemoryStorage,
    path: PathBuf,
    scope_fill: Vec<String>,
    ttl_ms: u64,
    cap: usize,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    write_lock: tokio::sync::Mutex<()>,
}

/// Ошибка стора на живом процессе — в журнал громко: файл один на всех
/// регистрантов, тихий 500 прятал бы порчу носителя.
fn logged(e: StorageError) -> StorageError {
    tracing::error!(event = "oauth.store_failed", error = %e);
    e
}

impl FileClientStore {
    pub fn new(
        path: PathBuf,
        scope_fill: Vec<String>,
        ttl_days: u64,
        cap: usize,
        clock: Arc<dyn uwuwu_usecase::Clock>,
    ) -> Self {
        Self {
            inner: MemoryStorage::new(),
            path,
            scope_fill,
            ttl_ms: ttl_days.saturating_mul(24 * 60 * 60 * 1000),
            cap,
            clock,
            write_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Стартовая загрузка: файл → память, затем свип.
    pub async fn bootstrap(&self) -> Result<(), StorageError> {
        let file = read_clients(&self.path)?;
        for row in file.clients.values() {
            let _ = self.inner.put_client(row.client.clone()).await;
        }
        self.sweep().await;
        Ok(())
    }

    /// Снос просроченных без единой авторизации — из файла И памяти.
    pub async fn sweep(&self) {
        let _guard = self.write_lock.lock().await;
        if let Err(e) = self.sweep_locked().await {
            tracing::warn!(event = "oauth.sweep_failed", error = %e, "свип пропущен");
        }
    }

    /// Метка «авторизована»: ставится согласием (Allow) до выдачи кода —
    /// первое наблюдаемое использование регистрации; код/токен ещё впереди.
    pub async fn mark_authorized(&self, client_id: &ClientId) {
        let _guard = self.write_lock.lock().await;
        let mut file = match read_clients(&self.path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(event = "oauth.mark_unreadable", error = %e, "метка потеряна");
                return;
            }
        };
        if file.clients.get_mut(client_id.as_str()).is_none() {
            tracing::debug!(
                event = "oauth.mark_unknown",
                "метка для неизвестного клиента"
            );
            return;
        }
        let row = file
            .clients
            .get_mut(client_id.as_str())
            .expect("row present");
        row.authorized = true;
        row.updated_ms = self.clock.now_ms();
        if let Err(e) = save_clients(&self.path, &file) {
            tracing::warn!(event = "oauth.mark_failed", error = %e, "метка не сохранена");
        }
    }
}

impl Storage for FileClientStore {
    oauth_as::delegate_storage! {
        to inner;
        put_device_grant, get_device_grant, find_device_grant_by_user_code, take_device_grant,
        compare_and_swap_device_grant, put_authorization_code, compare_and_swap_authorization_code,
        take_authorization_code, put_token, get_token, delete_token, put_refresh_token,
        get_refresh_token, rotate_refresh_token, take_refresh_token, revoke_token_family,
        sweep_expired,
    }

    async fn get_client(&self, client_id: &ClientId) -> Result<Option<Arc<Client>>, StorageError> {
        self.inner.get_client(client_id).await
    }

    async fn put_client(&self, client: Client) -> Result<(), StorageError> {
        let _guard = self.write_lock.lock().await;
        let mut filled = client;
        super::file::fill_empty_scopes(&mut filled, &self.scope_fill);
        self.sweep_locked().await.map_err(logged)?;
        let mut file = read_clients(&self.path).map_err(logged)?;
        // Кап — только новые записи: обновление существующей не должно
        // отказывать рабочей регистрации из-за чужого переподключения.
        if !file.clients.contains_key(filled.client_id.as_str()) && file.clients.len() >= self.cap {
            tracing::warn!(event = "oauth.client_cap", "кап регистраций достигнут");
            return Err(StorageError::new("oauth client cap reached"));
        }
        self.inner.put_client(filled.clone()).await?;
        let authorized = file
            .clients
            .get(filled.client_id.as_str())
            .map(|row| row.authorized)
            .unwrap_or(false);
        file.clients.insert(
            filled.client_id.as_str().to_string(),
            ClientRow {
                client: filled,
                authorized,
                updated_ms: self.clock.now_ms(),
            },
        );
        save_clients(&self.path, &file)
    }

    async fn compare_and_swap_client(
        &self,
        expected: &Client,
        updated: Client,
    ) -> Result<bool, StorageError> {
        let _guard = self.write_lock.lock().await;
        let mut filled = updated;
        super::file::fill_empty_scopes(&mut filled, &self.scope_fill);
        if !self
            .inner
            .compare_and_swap_client(expected, filled.clone())
            .await?
        {
            return Ok(false);
        }
        let mut file = read_clients(&self.path).map_err(logged)?;
        if let Some(row) = file.clients.get_mut(filled.client_id.as_str()) {
            row.client = filled;
            row.updated_ms = self.clock.now_ms();
            save_clients(&self.path, &file)?;
        }
        Ok(true)
    }

    async fn delete_client(
        &self,
        client_id: &ClientId,
        window: oauth_as::store::RevocationWindow,
    ) -> Result<bool, StorageError> {
        let _guard = self.write_lock.lock().await;
        let existed = self.inner.delete_client(client_id, window).await?;
        let mut file = read_clients(&self.path).map_err(logged)?;
        if file.clients.remove(client_id.as_str()).is_some() {
            save_clients(&self.path, &file)?;
        }
        Ok(existed)
    }
}

impl FileClientStore {
    /// Свип под уже взятым локом: общую точку вызывают put и sweep.
    /// Чистит файл и память разом — иначе «просрочка» живёт в inner.
    async fn sweep_locked(&self) -> Result<(), StorageError> {
        let now = self.clock.now_ms();
        let mut file = read_clients(&self.path)?;
        let mut swept_ids = Vec::new();
        file.clients.retain(|id, row| {
            let stale = !row.authorized && now.saturating_sub(row.updated_ms) > self.ttl_ms;
            if stale {
                swept_ids.push(id.clone());
            }
            !stale
        });
        if swept_ids.is_empty() {
            return Ok(());
        }
        save_clients(&self.path, &file)?;
        let window = || oauth_as::store::RevocationWindow {
            recorded_at: std::time::UNIX_EPOCH + std::time::Duration::from_millis(now),
            until: std::time::UNIX_EPOCH + std::time::Duration::from_millis(now),
        };
        let mut swept = 0usize;
        for id in swept_ids {
            if self
                .inner
                .delete_client(&ClientId::new(&id), window())
                .await
                .unwrap_or(false)
            {
                swept += 1;
            }
        }
        tracing::debug!(event = "oauth.sweep", swept, "выметено из памяти и файла");
        Ok(())
    }
}

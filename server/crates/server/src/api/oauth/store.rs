//! Постоянные DCR-регистрации (#1814): обёртка над `MemoryStorage`.
//! Только четыре клиентских метода — в `/data/oauth-clients.json`
//! (атомарная запись по образцу `state.rs`); остальное — делегат в память.
//! Шов часов — `Clock`: TTL-тест без ожидания 30 дней.

use oauth_as::{store::MemoryStorage, Client, ClientId, ScopeSet, Storage, StorageError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Запись файла: клиент + метка «авторизована» + штамп обновления.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClientRow {
    client: Client,
    #[serde(default)]
    authorized: bool,
    updated_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ClientFile {
    #[serde(default)]
    clients: BTreeMap<String, ClientRow>,
}

/// Хранилище регистраций: клиенты — файл, коды/токены — память.
pub struct FileClientStore {
    inner: MemoryStorage,
    path: PathBuf,
    scope_fill: Vec<String>,
    ttl_ms: u64,
    cap: usize,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    write_lock: Mutex<()>,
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
            write_lock: Mutex::new(()),
        }
    }

    /// Стартовая загрузка: файл → память, затем свип. Вызывать один раз
    /// из async-контекста до монтирования роутера.
    pub async fn bootstrap(&self) {
        let file = self.read_file();
        for row in file.clients.values() {
            let _ = self.inner.put_client(row.client.clone()).await;
        }
        self.sweep();
    }

    /// Шов круга 4: пустой DCR-`scope` заполняется конфигом — иначе
    /// клиент регистрируется, но подключиться не может никогда.
    fn fill_empty_scopes(&self, client: &mut Client) {
        let allowed_empty = client.allowed_scopes.iter().next().is_none();
        let default_empty = client.default_scopes.iter().next().is_none();
        if !(allowed_empty && default_empty) {
            return;
        }
        if let Ok(fill) = ScopeSet::from_tokens(self.scope_fill.iter()) {
            client.allowed_scopes = fill.clone();
            client.default_scopes = fill;
        }
    }

    fn read_file(&self) -> ClientFile {
        match std::fs::read(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => ClientFile::default(),
            Err(e) => {
                tracing::warn!(event = "oauth.clients_unreadable", error = %e, "читаем как пустой");
                ClientFile::default()
            }
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                tracing::warn!(event = "oauth.clients_corrupt", error = %e, "читаем как пустой");
                ClientFile::default()
            }),
        }
    }

    fn save_file(&self, file: &ClientFile) -> Result<(), StorageError> {
        let _guard = self.write_lock.lock().expect("oauth file lock");
        let raw = serde_json::to_vec_pretty(file)
            .map_err(|e| StorageError::new(format!("oauth clients serialize: {e}")))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| StorageError::new(format!("oauth mkdir: {e}")))?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, &raw)
            .map_err(|e| StorageError::new(format!("oauth write tmp: {e}")))?;
        std::fs::rename(&tmp, &self.path)
            .map_err(|e| StorageError::new(format!("oauth rename: {e}")))?;
        Ok(())
    }

    /// Снос просроченных без единой авторизации; авторизованные вечны
    /// (чистятся только ручным сбросом по ранбуку — записанный остаток).
    pub fn sweep(&self) {
        let mut file = self.read_file();
        let now = self.clock.now_ms();
        let before = file.clients.len();
        file.clients
            .retain(|_, row| row.authorized || now.saturating_sub(row.updated_ms) <= self.ttl_ms);
        if file.clients.len() != before {
            if let Err(e) = self.save_file(&file) {
                tracing::warn!(event = "oauth.sweep_failed", error = %e, "свип не сохранён");
            }
        }
    }

    /// Метка «авторизована»: первая выдача кода в consent-пути хоста.
    pub fn mark_authorized(&self, client_id: &ClientId) {
        let mut file = self.read_file();
        if let Some(row) = file.clients.get_mut(client_id.as_str()) {
            row.authorized = true;
            row.updated_ms = self.clock.now_ms();
            if let Err(e) = self.save_file(&file) {
                tracing::warn!(event = "oauth.mark_failed", error = %e, "метка не сохранена");
            }
        }
    }
}

impl Storage for FileClientStore {
    oauth_as::delegate_storage! {
        to inner;
        put_device_grant, get_device_grant, find_device_grant_by_user_code,
        take_device_grant, compare_and_swap_device_grant,
        put_authorization_code, compare_and_swap_authorization_code,
        take_authorization_code,
        put_token, get_token, delete_token,
        put_refresh_token, get_refresh_token, rotate_refresh_token,
        take_refresh_token, revoke_token_family,
        sweep_expired,
    }

    async fn get_client(&self, client_id: &ClientId) -> Result<Option<Arc<Client>>, StorageError> {
        self.inner.get_client(client_id).await
    }

    async fn put_client(&self, client: Client) -> Result<(), StorageError> {
        let mut filled = client;
        self.fill_empty_scopes(&mut filled);
        self.sweep();
        let file = self.read_file();
        // Кап — только новые записи: обновление существующей (CAS идёт
        // мимо put) не должно отказывать рабочей регистрации.
        if !file.clients.contains_key(filled.client_id.as_str()) && file.clients.len() >= self.cap {
            tracing::warn!(event = "oauth.client_cap", "кап регистраций достигнут");
            return Err(StorageError::new("oauth client cap reached"));
        }
        self.inner.put_client(filled.clone()).await?;
        let mut file = self.read_file();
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
        self.save_file(&file)
    }

    async fn compare_and_swap_client(
        &self,
        expected: &Client,
        updated: Client,
    ) -> Result<bool, StorageError> {
        let mut filled = updated;
        self.fill_empty_scopes(&mut filled);
        if !self
            .inner
            .compare_and_swap_client(expected, filled.clone())
            .await?
        {
            return Ok(false);
        }
        let mut file = self.read_file();
        if let Some(row) = file.clients.get_mut(filled.client_id.as_str()) {
            row.client = filled;
            row.updated_ms = self.clock.now_ms();
            self.save_file(&file)?;
        }
        Ok(true)
    }

    async fn delete_client(
        &self,
        client_id: &ClientId,
        window: oauth_as::store::RevocationWindow,
    ) -> Result<bool, StorageError> {
        let existed = self.inner.delete_client(client_id, window).await?;
        let mut file = self.read_file();
        if file.clients.remove(client_id.as_str()).is_some() {
            self.save_file(&file)?;
        }
        Ok(existed)
    }
}

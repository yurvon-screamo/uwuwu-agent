//! Постоянные DCR-регистрации (#1814): обёртка над `MemoryStorage`.
//! Четыре клиентских метода — в `/data/oauth-clients.json`, остальное —
//! делегат в память. Инвариант: файл и память меняются под одним
//! tokio-локом `write_lock` (read → modify → save; лок берётся и в
//! `store.rs`, и в `store_impl.rs`); битый файл — улика + громкий
//! отказ старта, а не тихий сброс.

use super::file::{read_clients, save_clients};
use super::redb_tokens::TokenPersist;
use oauth_as::{store::MemoryStorage, ClientId, Storage, StorageError};
use std::path::PathBuf;
use std::sync::Arc;

/// Хранилище регистраций: клиенты — файл, токены — redb поверх памяти.
pub struct FileClientStore {
    pub(crate) inner: MemoryStorage,
    pub(crate) tokens: Arc<TokenPersist>,
    pub(crate) path: PathBuf,
    pub(crate) scope_fill: Vec<String>,
    pub(crate) ttl_ms: u64,
    pub(crate) cap: usize,
    pub(crate) clock: Arc<dyn uwuwu_usecase::Clock>,
    pub(crate) write_lock: tokio::sync::Mutex<()>,
}

/// Ошибка стора на живом процессе — в журнал громко: файл один на всех
/// регистрантов, тихий 500 прятал бы порчу носителя.
pub(crate) fn logged(e: StorageError) -> StorageError {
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
    ) -> Result<Self, StorageError> {
        let tokens_path = path.with_file_name("oauth-tokens.redb");
        let tokens = Arc::new(TokenPersist::open(&tokens_path)?);
        Ok(Self {
            inner: MemoryStorage::new(),
            tokens,
            path,
            scope_fill,
            ttl_ms: ttl_days.saturating_mul(24 * 60 * 60 * 1000),
            cap,
            clock,
            write_lock: tokio::sync::Mutex::new(()),
        })
    }

    /// Стартовая загрузка: файл → память, затем свип. Битый файл —
    /// улика в сторону + громкий отказ (канон проекта).
    pub async fn bootstrap(&self) -> Result<(), StorageError> {
        let file = match read_clients(&self.path) {
            Ok(file) => file,
            Err(e) => {
                let quarantined = super::file::quarantine_corrupt(&self.path);
                tracing::debug!(event = "oauth.corrupt_quarantined", quarantined);
                return Err(e);
            }
        };
        for row in file.clients.values() {
            let _ = self.inner.put_client(row.client.clone()).await;
        }
        self.sweep().await;
        Ok(())
    }

    /// Снос просроченных без единой авторизации — из файла И памяти.
    /// Ошибки уже громко записаны внутри `sweep_locked` через `logged()`,
    /// повторная запись здесь дублировала бы одну ошибку дважды.
    pub async fn sweep(&self) {
        let _guard = self.write_lock.lock().await;
        let _ = self.sweep_locked().await;
    }

    /// Метка «авторизована»: ставится согласием (Allow) до выдачи кода —
    /// первое наблюдаемое использование регистрации; код/токен впереди.
    /// Ошибки — через общий `logged()` (событие `oauth.store_failed`),
    /// чтобы алерт на носитель видел и DCR, и Allow.
    pub async fn mark_authorized(&self, client_id: &ClientId) {
        let _guard = self.write_lock.lock().await;
        let mut file = match read_clients(&self.path) {
            Ok(file) => file,
            Err(e) => {
                let _ = logged(e);
                return;
            }
        };
        if let Some(row) = file.clients.get_mut(client_id.as_str()) {
            row.authorized = true;
            row.updated_ms = self.clock.now_ms();
        } else {
            tracing::debug!(
                event = "oauth.mark_unknown",
                "метка для неизвестного клиента"
            );
            return;
        }
        if let Err(e) = save_clients(&self.path, &file) {
            let _ = logged(e);
        }
    }

    /// Список регистраций из файла под тем же `write_lock`, что
    /// запись и удаление (#2375): чтение из стора, а не из файла
    /// в обход памяти.
    pub async fn list_clients(&self) -> Result<Vec<super::file::ClientRow>, StorageError> {
        let _guard = self.write_lock.lock().await;
        let file = read_clients(&self.path).map_err(logged)?;
        Ok(file.clients.into_values().collect())
    }

    /// PATCH-правка строки (#2531 S5): только paused/name/scopes,
    /// обновляет файл и память под `write_lock`; None — клиента нет.
    /// Scopes ставятся в allowed и default разом, как при регистрации
    /// библиотеки (пустой набор сюда не доходит — валидация в admin).
    pub async fn patch_client(
        &self,
        client_id: &str,
        paused: Option<bool>,
        name: Option<String>,
        scopes: Option<oauth_as::ScopeSet>,
    ) -> Result<Option<super::file::ClientRow>, StorageError> {
        let _guard = self.write_lock.lock().await;
        let mut file = read_clients(&self.path).map_err(logged)?;
        let Some(row) = file.clients.get_mut(client_id) else {
            return Ok(None);
        };
        if let Some(p) = paused {
            row.paused = p;
        }
        if let Some(n) = name {
            row.client.name = Some(n);
        }
        if let Some(s) = scopes {
            row.client.allowed_scopes = s.clone();
            row.client.default_scopes = s;
        }
        row.updated_ms = self.clock.now_ms();
        let updated = row.clone();
        save_clients(&self.path, &file).map_err(logged)?;
        // Память обязана видеть новое имя/scope сразу (пауза читается
        // из файла в get_client, имя/scope — из памяти библиотеки).
        let _ = self.inner.put_client(updated.client.clone()).await;
        Ok(Some(updated))
    }

    /// Свип под уже взятым локом: общую точку вызывают put и sweep.
    /// Чистит файл и память разом — иначе «просрочка» живёт в inner.
    pub(crate) async fn sweep_locked(&self) -> Result<(), StorageError> {
        let now = self.clock.now_ms();
        let mut file = read_clients(&self.path).map_err(logged)?;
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
        save_clients(&self.path, &file).map_err(logged)?;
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

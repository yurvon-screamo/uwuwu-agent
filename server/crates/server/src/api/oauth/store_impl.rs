//! Trait-impl стора (#1814): делегат в память + 4 клиентских
//! метода в файл. Блокировка — общий `write_lock` стора (берётся
//! и здесь, и в `store.rs`); инвариант «файл и память под одним
//! локом» держится на обоих файлах через `pub(crate)`-поля.

use super::file::{read_clients, save_clients, ClientRow};
use super::store::{logged, FileClientStore};
use oauth_as::{Client, ClientId, IssuedToken, RefreshTokenRecord, Storage, StorageError};
use std::sync::Arc;

/// Единственный текст ошибки капа (#2375): admin-различение ветки
/// капа при гонке пре-чек/запись сверяется с этой константой
/// точным равенством, а не подстрокой.
pub(crate) const CAP_MESSAGE: &str = "oauth client cap reached";

impl Storage for FileClientStore {
    oauth_as::delegate_storage! {
        to inner;
        put_device_grant, get_device_grant, find_device_grant_by_user_code, take_device_grant,
        compare_and_swap_device_grant, put_authorization_code, compare_and_swap_authorization_code,
        take_authorization_code, sweep_expired,
    }

    async fn get_client(&self, client_id: &ClientId) -> Result<Option<Arc<Client>>, StorageError> {
        // Пауза (#2531 S5): поставленный на паузу клиент протоколу не
        // виден — authorize и выдача/обновление токенов библиотеки
        // идут через get_client. Уже выданные токены живут в
        // get_token и паузой не трогаются (отзыв — delete_client).
        let paused = match read_clients(&self.path) {
            Ok(file) => file
                .clients
                .get(client_id.as_str())
                .map(|row| row.paused)
                .unwrap_or(false),
            // Битый файл на живом чтении — громко в журнал, но клиент
            // из памяти не прячем (контракт стора: чтение с уликой,
            // отказ — только запись).
            Err(e) => {
                let _ = logged(e);
                false
            }
        };
        if paused {
            return Ok(None);
        }
        self.inner.get_client(client_id).await
    }

    async fn put_token(
        &self,
        token: IssuedToken,
    ) -> Result<oauth_as::store::WriteOutcome, StorageError> {
        self.mirror_put_token(token).await
    }

    async fn get_token(
        &self,
        access_token: &str,
    ) -> Result<Option<Arc<IssuedToken>>, StorageError> {
        self.cached_token(access_token).await
    }

    async fn delete_token(&self, access_token: &str) -> Result<(), StorageError> {
        self.inner.delete_token(access_token).await?;
        self.tokens.delete_token(access_token)
    }

    async fn put_refresh_token(
        &self,
        record: RefreshTokenRecord,
    ) -> Result<oauth_as::store::WriteOutcome, StorageError> {
        self.mirror_put_refresh(record).await
    }

    async fn get_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<Arc<RefreshTokenRecord>>, StorageError> {
        self.cached_refresh(refresh_token).await
    }

    async fn rotate_refresh_token(
        &self,
        expected: &RefreshTokenRecord,
        spent: &RefreshTokenRecord,
        access: &IssuedToken,
        next: Option<&RefreshTokenRecord>,
    ) -> Result<bool, StorageError> {
        self.mirror_rotate(expected, spent, access, next).await
    }

    async fn take_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<RefreshTokenRecord>, StorageError> {
        self.mirror_take_refresh(refresh_token).await
    }

    async fn revoke_token_family(
        &self,
        family_id: &str,
        window: oauth_as::store::RevocationWindow,
    ) -> Result<u64, StorageError> {
        self.mirror_revoke_family(family_id, window).await
    }

    async fn put_client(&self, client: Client) -> Result<(), StorageError> {
        let _guard = self.write_lock.lock().await;
        let mut filled = client;
        super::file::fill_empty_scopes(&mut filled, &self.scope_fill);
        // Свип уже пишет свой отказ в журнал сам (logged внутри);
        // повторный logged здесь дублировал бы одну ошибку дважды.
        self.sweep_locked().await?;
        let mut file = read_clients(&self.path).map_err(logged)?;
        // Кап — только новые записи: обновление существующей не должно
        // отказывать рабочей регистрации из-за чужого переподключения.
        if !file.clients.contains_key(filled.client_id.as_str()) && file.clients.len() >= self.cap {
            tracing::warn!(event = "oauth.client_cap", "кап регистраций достигнут");
            return Err(StorageError::new(CAP_MESSAGE));
        }
        self.inner
            .put_client(filled.clone())
            .await
            .map_err(logged)?;
        let (authorized, paused) = file
            .clients
            .get(filled.client_id.as_str())
            .map(|row| (row.authorized, row.paused))
            .unwrap_or((false, false));
        file.clients.insert(
            filled.client_id.as_str().to_string(),
            ClientRow {
                client: filled,
                authorized,
                paused,
                updated_ms: self.clock.now_ms(),
            },
        );
        save_clients(&self.path, &file).map_err(logged)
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
            .await
            .map_err(logged)?
        {
            return Ok(false);
        }
        let mut file = read_clients(&self.path).map_err(logged)?;
        if let Some(row) = file.clients.get_mut(filled.client_id.as_str()) {
            row.client = filled;
            row.updated_ms = self.clock.now_ms();
            save_clients(&self.path, &file).map_err(logged)?;
        }
        Ok(true)
    }

    async fn delete_client(
        &self,
        client_id: &ClientId,
        window: oauth_as::store::RevocationWindow,
    ) -> Result<bool, StorageError> {
        let _guard = self.write_lock.lock().await;
        let existed = self
            .inner
            .delete_client(client_id, window)
            .await
            .map_err(logged)?;
        if let Err(e) = self.tokens.purge_client(client_id.as_str()) {
            let _ = logged(e);
        }
        let mut file = read_clients(&self.path).map_err(logged)?;
        if file.clients.remove(client_id.as_str()).is_some() {
            save_clients(&self.path, &file).map_err(logged)?;
        }
        Ok(existed)
    }
}

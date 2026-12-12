//! Зеркальные хелперы токенов поверх `MemoryStorage` (#2350): запись
//! в память сначала (барьеры отзыва решают), в redb — после успеха;
//! чтение — память, при промахе redb с ре-гидрацией в память (барьер
//! может отказать — тогда запись мёртва и в redb её не держим).

use super::store::FileClientStore;
use oauth_as::store::{RevocationWindow, StorageError, WriteOutcome};
use oauth_as::{IssuedToken, RefreshTokenRecord, Storage};
use std::sync::Arc;

macro_rules! mirror_pair {
    ($put:ident, $get:ident, $ty:ty, $key:ident, $pput:ident, $pget:ident, $pdel:ident, $iput:ident, $iget:ident) => {
        pub(super) async fn $put(&self, value: $ty) -> Result<WriteOutcome, StorageError> {
            let key = value.$key.clone();
            match self.inner.$iput(value.clone()).await? {
                WriteOutcome::Applied => {
                    self.tokens.$pput(&value)?;
                    Ok(WriteOutcome::Applied)
                }
                other => {
                    let _ = self.tokens.$pdel(&key);
                    Ok(other)
                }
            }
        }

        pub(super) async fn $get(&self, key: &str) -> Result<Option<Arc<$ty>>, StorageError> {
            if let Some(v) = self.inner.$iget(key).await? {
                return Ok(Some(v));
            }
            let Some(v) = self.tokens.$pget(key)? else {
                return Ok(None);
            };
            match self.inner.$iput(v.clone()).await? {
                WriteOutcome::Applied => Ok(Some(Arc::new(v))),
                WriteOutcome::RefusedRevoked => {
                    self.tokens.$pdel(key)?;
                    Ok(None)
                }
            }
        }
    };
}

impl FileClientStore {
    mirror_pair!(
        mirror_put_token,
        cached_token,
        IssuedToken,
        access_token,
        put_token,
        get_token,
        delete_token,
        put_token,
        get_token
    );
    mirror_pair!(
        mirror_put_refresh,
        cached_refresh,
        RefreshTokenRecord,
        refresh_token,
        put_refresh,
        get_refresh,
        delete_refresh,
        put_refresh_token,
        get_refresh_token
    );

    pub(super) async fn mirror_rotate(
        &self,
        expected: &RefreshTokenRecord,
        spent: &RefreshTokenRecord,
        access: &IssuedToken,
        next: Option<&RefreshTokenRecord>,
    ) -> Result<bool, StorageError> {
        self.cached_refresh(&expected.refresh_token).await?;
        let ok = self
            .inner
            .rotate_refresh_token(expected, spent, access, next)
            .await?;
        if ok {
            self.tokens.put_refresh(spent)?;
            self.tokens.put_token(access)?;
            if let Some(next) = next {
                self.tokens.put_refresh(next)?;
            }
        }
        Ok(ok)
    }

    pub(super) async fn mirror_take_refresh(
        &self,
        key: &str,
    ) -> Result<Option<RefreshTokenRecord>, StorageError> {
        if let Some(rec) = self.inner.take_refresh_token(key).await? {
            self.tokens.delete_refresh(key)?;
            return Ok(Some(rec));
        }
        let rec = self.tokens.get_refresh(key)?;
        if rec.is_some() {
            self.tokens.delete_refresh(key)?;
        }
        Ok(rec)
    }

    pub(super) async fn mirror_revoke_family(
        &self,
        family_id: &str,
        window: RevocationWindow,
    ) -> Result<u64, StorageError> {
        let token_keys = self.tokens.token_family_keys(family_id)?;
        let refresh_keys = self.tokens.refresh_family_keys(family_id)?;
        let mut absent = 0u64;
        for k in &token_keys {
            if self.inner.get_token(k).await?.is_none() {
                absent += 1;
            }
        }
        for k in &refresh_keys {
            if self.inner.get_refresh_token(k).await?.is_none() {
                absent += 1;
            }
        }
        let inner_count = self.inner.revoke_token_family(family_id, window).await?;
        for k in &token_keys {
            self.tokens.delete_token(k)?;
        }
        for k in &refresh_keys {
            self.tokens.delete_refresh(k)?;
        }
        Ok(inner_count + absent)
    }
}

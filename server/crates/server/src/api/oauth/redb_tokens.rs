//! Персист OAuth-токенов в redb (#2350): access и refresh переживают
//! рестарт; барьеры и ротация остаются у `MemoryStorage`, redb — зеркало.

use super::store::logged;
use oauth_as::store::StorageError;
use oauth_as::{IssuedToken, RefreshTokenRecord};
use redb::{Builder, Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::path::Path;
use std::sync::Arc;

const TOKENS_TABLE: &str = "oauth_tokens";
const REFRESH_TABLE: &str = "oauth_refresh";
const CACHE_BYTES: usize = 16 * 1024 * 1024;

fn err(message: String) -> StorageError {
    logged(StorageError::new(message))
}
fn def(table: &'static str) -> TableDefinition<'static, &'static str, &'static str> {
    TableDefinition::new(table)
}
pub(crate) struct TokenPersist {
    db: Arc<Database>,
}

impl TokenPersist {
    pub(super) fn open(path: &Path) -> Result<Self, StorageError> {
        let db = Builder::new()
            .set_cache_size(CACHE_BYTES)
            .create(path)
            .map_err(|e| err(format!("redb open {}: {e}", path.display())))?;
        let store = Self { db: Arc::new(db) };
        store.ensure_tables()?;
        Ok(store)
    }

    fn ensure_tables(&self) -> Result<(), StorageError> {
        let txn = self
            .db
            .begin_write()
            .map_err(|e| err(format!("redb begin_write: {e}")))?;
        for name in [TOKENS_TABLE, REFRESH_TABLE] {
            txn.open_table(def(name))
                .map_err(|e| err(format!("redb create table {name}: {e}")))?;
        }
        txn.commit().map_err(|e| err(format!("redb commit: {e}")))
    }

    fn put_named(&self, table: &'static str, key: &str, value: &str) -> Result<(), StorageError> {
        let txn = self
            .db
            .begin_write()
            .map_err(|e| err(format!("redb begin_write: {e}")))?;
        {
            let mut t = txn
                .open_table(def(table))
                .map_err(|e| err(format!("redb open_table {table}: {e}")))?;
            t.insert(key, value)
                .map_err(|e| err(format!("redb insert {table}: {e}")))?;
        }
        txn.commit().map_err(|e| err(format!("redb commit: {e}")))
    }

    fn get_named(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError> {
        let txn = self
            .db
            .begin_read()
            .map_err(|e| err(format!("redb begin_read: {e}")))?;
        let t = txn
            .open_table(def(table))
            .map_err(|e| err(format!("redb open_table {table}: {e}")))?;
        let found = t
            .get(key)
            .map_err(|e| err(format!("redb get {table}: {e}")))?;
        Ok(found.map(|g| g.value().to_owned()))
    }

    fn delete_named(&self, table: &'static str, key: &str) -> Result<(), StorageError> {
        let txn = self
            .db
            .begin_write()
            .map_err(|e| err(format!("redb begin_write: {e}")))?;
        {
            let mut t = txn
                .open_table(def(table))
                .map_err(|e| err(format!("redb open_table {table}: {e}")))?;
            t.remove(key)
                .map_err(|e| err(format!("redb remove {table}: {e}")))?;
        }
        txn.commit().map_err(|e| err(format!("redb commit: {e}")))
    }

    fn scan_named(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError> {
        let txn = self
            .db
            .begin_read()
            .map_err(|e| err(format!("redb begin_read: {e}")))?;
        let t = txn
            .open_table(def(table))
            .map_err(|e| err(format!("redb open_table {table}: {e}")))?;
        let mut rows = Vec::new();
        for row in t
            .iter()
            .map_err(|e| err(format!("redb iter {table}: {e}")))?
        {
            let (k, v) = row.map_err(|e| err(format!("redb iter {table}: {e}")))?;
            rows.push((k.value().to_owned(), v.value().to_owned()));
        }
        Ok(rows)
    }

    fn encode<T: serde::Serialize>(what: &str, value: &T) -> Result<String, StorageError> {
        serde_json::to_string(value).map_err(|e| err(format!("redb encode {what}: {e}")))
    }

    fn decode<T: serde::de::DeserializeOwned>(what: &str, json: &str) -> Result<T, StorageError> {
        serde_json::from_str(json).map_err(|e| err(format!("redb decode {what}: {e}")))
    }

    fn scan_decoded<T: serde::de::DeserializeOwned>(
        &self,
        table: &'static str,
        what: &str,
    ) -> Result<Vec<(String, T)>, StorageError> {
        let mut rows = Vec::new();
        for (key, json) in self.scan_named(table)? {
            rows.push((key.clone(), Self::decode(what, &json)?));
        }
        Ok(rows)
    }

    pub(super) fn put_token(&self, token: &IssuedToken) -> Result<(), StorageError> {
        let json = Self::encode("token", token)?;
        self.put_named(TOKENS_TABLE, &token.access_token, &json)
    }

    pub(super) fn get_token(&self, key: &str) -> Result<Option<IssuedToken>, StorageError> {
        match self.get_named(TOKENS_TABLE, key)? {
            Some(json) => Ok(Some(Self::decode("token", &json)?)),
            None => Ok(None),
        }
    }

    pub(super) fn delete_token(&self, key: &str) -> Result<(), StorageError> {
        self.delete_named(TOKENS_TABLE, key)
    }

    pub(super) fn put_refresh(&self, record: &RefreshTokenRecord) -> Result<(), StorageError> {
        let json = Self::encode("refresh", record)?;
        self.put_named(REFRESH_TABLE, &record.refresh_token, &json)
    }

    pub(super) fn get_refresh(
        &self,
        key: &str,
    ) -> Result<Option<RefreshTokenRecord>, StorageError> {
        match self.get_named(REFRESH_TABLE, key)? {
            Some(json) => Ok(Some(Self::decode("refresh", &json)?)),
            None => Ok(None),
        }
    }

    pub(super) fn delete_refresh(&self, key: &str) -> Result<(), StorageError> {
        self.delete_named(REFRESH_TABLE, key)
    }

    pub(super) fn purge_client(&self, client_id: &str) -> Result<(), StorageError> {
        for (key, token) in self.scan_decoded::<IssuedToken>(TOKENS_TABLE, "token")? {
            if token.client_id.as_str() == client_id {
                self.delete_token(&key)?;
            }
        }
        for (key, record) in self.scan_decoded::<RefreshTokenRecord>(REFRESH_TABLE, "refresh")? {
            if record.client_id.as_str() == client_id {
                self.delete_refresh(&key)?;
            }
        }
        Ok(())
    }

    pub(super) fn token_family_keys(&self, family_id: &str) -> Result<Vec<String>, StorageError> {
        let mut keys = Vec::new();
        for (key, token) in self.scan_decoded::<IssuedToken>(TOKENS_TABLE, "token")? {
            if token.family_id.as_deref() == Some(family_id) {
                keys.push(key);
            }
        }
        Ok(keys)
    }

    pub(super) fn refresh_family_keys(&self, family_id: &str) -> Result<Vec<String>, StorageError> {
        let mut keys = Vec::new();
        for (key, record) in self.scan_decoded::<RefreshTokenRecord>(REFRESH_TABLE, "refresh")? {
            if record.family_id == family_id {
                keys.push(key);
            }
        }
        Ok(keys)
    }
}

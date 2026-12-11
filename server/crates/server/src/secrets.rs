//! Redb-адаптер хранилища секретов (#1892): файл рядом со state.json на
//! volume, таблица `secrets_<project>` на проект, кэш ограничен
//! `Builder::set_cache_size` из секции `[secrets]` (16 МиБ — слово
//! владельца 09.12.2026; дефолт redb 1 GiB не принимается).
//!
//! Файл открывается один раз на старте; таблицы проектов из конфига
//! создаются при открытии. Неоткрываемый существующий файл — ошибка
//! открытия наружу (главная решает: сервер стартует, тулы отказывают,
//! файл не перезаписывается).

use async_trait::async_trait;
use redb::{Builder, Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::path::Path;
use std::sync::Arc;
use uwuwu_domain::{SecretKey, SecretValue};
use uwuwu_usecase::{SecretStore, UsecaseError, UsecaseResult};

fn io(message: String) -> UsecaseError {
    UsecaseError::SecretIo(message)
}

/// Имя таблицы проекта. Непусто всегда (префикс) — гард обязателен:
/// `TableDefinition::new` паникует на пустом имени (docs.rs redb 5.0.1).
/// Определение строится в месте использования от локальной строки:
/// вернуть его наружу нельзя (заимствует имя).
fn table_name(project: &str) -> String {
    let name = format!("secrets_{project}");
    debug_assert!(!name.is_empty());
    name
}

pub struct RedbSecretStore {
    db: Arc<Database>,
    projects: Vec<String>,
}

impl RedbSecretStore {
    /// Открыть (создать при отсутствии) файл; кэш — из конфига.
    /// Существующий невалидный файл ошибкой возвращается, не трогается.
    pub fn open(
        path: &Path,
        cache_size_bytes: usize,
        projects: Vec<String>,
    ) -> Result<Self, String> {
        let db = Builder::new()
            .set_cache_size(cache_size_bytes)
            .create(path)
            .map_err(|e| format!("redb open {}: {e}", path.display()))?;
        let store = Self {
            db: Arc::new(db),
            projects,
        };
        store.ensure_tables()?;
        Ok(store)
    }

    fn ensure_tables(&self) -> Result<(), String> {
        let txn = self
            .db
            .begin_write()
            .map_err(|e| format!("redb begin_write: {e}"))?;
        for project in &self.projects {
            let name = table_name(project);
            let def = TableDefinition::<&str, &str>::new(name.as_str());
            // open_table в write-транзакции создаёт таблицу при отсутствии.
            txn.open_table(def)
                .map_err(|e| format!("redb create table {project}: {e}"))?;
        }
        txn.commit().map_err(|e| format!("redb commit: {e}"))?;
        Ok(())
    }
}

fn put_sync(
    db: &Database,
    project: &str,
    key: &SecretKey,
    value: &SecretValue,
) -> UsecaseResult<bool> {
    let name = table_name(project);
    let def = TableDefinition::<&str, &str>::new(name.as_str());
    let txn = db
        .begin_write()
        .map_err(|e| io(format!("begin_write: {e}")))?;
    let existed = {
        let mut table = txn
            .open_table(def)
            .map_err(|e| io(format!("open_table {project}: {e}")))?;
        let existed = table
            .get(key.as_str())
            .map_err(|e| io(format!("get {project}: {e}")))?
            .is_some();
        table
            .insert(key.as_str(), value.as_str())
            .map_err(|e| io(format!("insert {project}: {e}")))?;
        existed
    };
    txn.commit().map_err(|e| io(format!("commit: {e}")))?;
    Ok(existed)
}

fn get_sync(db: &Database, project: &str, key: &SecretKey) -> UsecaseResult<Option<SecretValue>> {
    let name = table_name(project);
    let def = TableDefinition::<&str, &str>::new(name.as_str());
    let txn = db
        .begin_read()
        .map_err(|e| io(format!("begin_read: {e}")))?;
    let table = txn
        .open_table(def)
        .map_err(|e| io(format!("open_table {project}: {e}")))?;
    let found = table
        .get(key.as_str())
        .map_err(|e| io(format!("get {project}: {e}")))?;
    Ok(found.map(|guard| SecretValue::new(guard.value().to_string())))
}

fn delete_sync(db: &Database, project: &str, key: &SecretKey) -> UsecaseResult<bool> {
    let name = table_name(project);
    let def = TableDefinition::<&str, &str>::new(name.as_str());
    let txn = db
        .begin_write()
        .map_err(|e| io(format!("begin_write: {e}")))?;
    let removed = {
        let mut table = txn
            .open_table(def)
            .map_err(|e| io(format!("open_table {project}: {e}")))?;
        let removed = table
            .remove(key.as_str())
            .map_err(|e| io(format!("remove {project}: {e}")))?
            .is_some();
        removed
    };
    txn.commit().map_err(|e| io(format!("commit: {e}")))?;
    Ok(removed)
}

fn list_keys_sync(db: &Database, project: &str) -> UsecaseResult<Vec<SecretKey>> {
    let name = table_name(project);
    let def = TableDefinition::<&str, &str>::new(name.as_str());
    let txn = db
        .begin_read()
        .map_err(|e| io(format!("begin_read: {e}")))?;
    let table = txn
        .open_table(def)
        .map_err(|e| io(format!("open_table {project}: {e}")))?;
    let range = table
        .iter()
        .map_err(|e| io(format!("iter {project}: {e}")))?;
    let mut keys = Vec::new();
    for entry in range {
        let (k, _v) = entry.map_err(|e| io(format!("iter {project}: {e}")))?;
        if let Some(parsed) = SecretKey::parse(k.value()) {
            keys.push(parsed);
        }
    }
    Ok(keys)
}

fn values_snapshot_sync(db: &Database, projects: &[String]) -> UsecaseResult<Vec<SecretValue>> {
    let mut out = Vec::new();
    for project in projects {
        let name = table_name(project);
        let def = TableDefinition::<&str, &str>::new(name.as_str());
        let txn = db
            .begin_read()
            .map_err(|e| io(format!("begin_read: {e}")))?;
        let table = txn
            .open_table(def)
            .map_err(|e| io(format!("open_table {project}: {e}")))?;
        let range = table
            .iter()
            .map_err(|e| io(format!("iter {project}: {e}")))?;
        for entry in range {
            let (_k, v) = entry.map_err(|e| io(format!("iter {project}: {e}")))?;
            out.push(SecretValue::new(v.value().to_string()));
        }
    }
    Ok(out)
}

#[async_trait]
impl SecretStore for RedbSecretStore {
    async fn put(
        &self,
        project: &str,
        key: &SecretKey,
        value: &SecretValue,
    ) -> UsecaseResult<bool> {
        // Синхронный redb (begin_write + commit с fsync) не держим на
        // async-воркере рантайма (#1892 review): операция — в blocking-пул.
        let db = self.db.clone();
        let project = project.to_string();
        let key = key.clone();
        let value = value.clone();
        tokio::task::spawn_blocking(move || put_sync(&db, &project, &key, &value))
            .await
            .map_err(|e| io(format!("join put: {e}")))?
    }

    async fn get(&self, project: &str, key: &SecretKey) -> UsecaseResult<Option<SecretValue>> {
        let db = self.db.clone();
        let project = project.to_string();
        let key = key.clone();
        tokio::task::spawn_blocking(move || get_sync(&db, &project, &key))
            .await
            .map_err(|e| io(format!("join get: {e}")))?
    }

    async fn delete(&self, project: &str, key: &SecretKey) -> UsecaseResult<bool> {
        let db = self.db.clone();
        let project = project.to_string();
        let key = key.clone();
        tokio::task::spawn_blocking(move || delete_sync(&db, &project, &key))
            .await
            .map_err(|e| io(format!("join delete: {e}")))?
    }

    async fn list_keys(&self, project: &str) -> UsecaseResult<Vec<SecretKey>> {
        let db = self.db.clone();
        let project = project.to_string();
        tokio::task::spawn_blocking(move || list_keys_sync(&db, &project))
            .await
            .map_err(|e| io(format!("join list_keys: {e}")))?
    }

    async fn values_snapshot(&self) -> UsecaseResult<Vec<SecretValue>> {
        let db = self.db.clone();
        let projects = self.projects.clone();
        tokio::task::spawn_blocking(move || values_snapshot_sync(&db, &projects))
            .await
            .map_err(|e| io(format!("join values_snapshot: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("uwuwu-secrets-{tag}-{}.redb", uuid::Uuid::new_v4()))
    }

    fn projects() -> Vec<String> {
        vec!["alpha".to_string(), "beta".to_string()]
    }

    #[tokio::test]
    async fn crud_and_isolation_persist_across_reopen() {
        let path = temp_path("crud");
        let key = SecretKey::parse("api_token").unwrap();
        {
            let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
            assert!(!store
                .put("alpha", &key, &SecretValue::new("значение-a".into()))
                .await
                .unwrap());
            assert!(store
                .put("alpha", &key, &SecretValue::new("значение-a2".into()))
                .await
                .unwrap());
            assert!(!store
                .put("beta", &key, &SecretValue::new("значение-b".into()))
                .await
                .unwrap());
            assert_eq!(
                store.get("alpha", &key).await.unwrap().unwrap().as_str(),
                "значение-a2"
            );
            assert_eq!(
                store.get("beta", &key).await.unwrap().unwrap().as_str(),
                "значение-b"
            );
            assert_eq!(store.list_keys("alpha").await.unwrap().len(), 1);
            let snap = store.values_snapshot().await.unwrap();
            assert_eq!(snap.len(), 2);
            assert!(snap.iter().any(|v| v.as_str() == "значение-a2"));
        }
        {
            // Переоткрытие того же файла: значения переживают рестарт.
            let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
            assert_eq!(
                store.get("alpha", &key).await.unwrap().unwrap().as_str(),
                "значение-a2"
            );
            assert!(store.delete("alpha", &key).await.unwrap());
            assert!(!store.delete("alpha", &key).await.unwrap());
            assert!(store.get("alpha", &key).await.unwrap().is_none());
            assert_eq!(
                store.get("beta", &key).await.unwrap().unwrap().as_str(),
                "значение-b"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn corrupt_file_is_refused_and_untouched() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "не redb вовсе".as_bytes()).unwrap();
        let err = RedbSecretStore::open(&path, 1024, projects())
            .err()
            .expect("битый файл обязан отказать");
        assert!(err.contains("redb open"), "текст отказа: {err}");
        // Гард единственной копии: файл не перезаписан.
        assert_eq!(std::fs::read(&path).unwrap(), "не redb вовсе".as_bytes());
        let _ = std::fs::remove_file(&path);
    }
}

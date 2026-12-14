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
use uwuwu_domain::{SecretEntry, SecretKey, SecretValue};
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

/// Meta-таблица описаний (#2507): префикс вне `secrets_*`-пространства
/// имён значений — иначе таблица значений проекта `meta_<p>` коллидирует
/// с meta-таблицей проекта `<p>` (ревью #2507, Common).
fn meta_table_name(project: &str) -> String {
    format!("desc_secrets_{project}")
}

/// Legacy-имя meta-таблицы первой редакции (#2507 до ревью): мигрирует
/// в `desc_secrets_*` при открытии, если проект `meta_<p>` не сконфигурирован
/// (иначе имя — его таблица значений, трогать нельзя).
fn legacy_meta_table_name(project: &str) -> String {
    format!("secrets_meta_{project}")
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
            for name in [table_name(project), meta_table_name(project)] {
                let def = TableDefinition::<&str, &str>::new(name.as_str());
                // open_table в write-транзакции создаёт таблицу при отсутствии.
                txn.open_table(def)
                    .map_err(|e| format!("redb create table {project}: {e}"))?;
            }
        }
        self.migrate_legacy_meta(&txn)?;
        txn.commit().map_err(|e| format!("redb commit: {e}"))?;
        Ok(())
    }

    /// Миграция legacy meta-таблиц первой редакции (#2507 ревью):
    /// `secrets_meta_<p>` → `desc_secrets_<p>` с переносом строк и
    /// сносом старой таблицы. Пропуск, когда проект `meta_<p>`
    /// сконфигурирован: имя тогда принадлежит его таблице значений.
    /// На боевом файле legacy-таблиц нет (фича не мержилась) — миграция
    /// no-op; молча терять описания она не даёт ни в каком случае.
    fn migrate_legacy_meta(&self, txn: &redb::WriteTransaction) -> Result<(), String> {
        use redb::TableHandle;
        let existing: Vec<String> = txn
            .list_tables()
            .map_err(|e| format!("redb list_tables: {e}"))?
            .map(|h| h.name().to_string())
            .collect();
        for project in &self.projects {
            if self.projects.contains(&format!("meta_{project}")) {
                continue;
            }
            let legacy = legacy_meta_table_name(project);
            if !existing.contains(&legacy) {
                continue;
            }
            let rows: Vec<(String, String)> = {
                let ldef = TableDefinition::<&str, &str>::new(legacy.as_str());
                let table = txn
                    .open_table(ldef)
                    .map_err(|e| format!("redb open legacy meta {project}: {e}"))?;
                let mut rows = Vec::new();
                for entry in table
                    .iter()
                    .map_err(|e| format!("redb iter legacy meta {project}: {e}"))?
                {
                    let (k, v) =
                        entry.map_err(|e| format!("redb iter legacy meta {project}: {e}"))?;
                    rows.push((k.value().to_string(), v.value().to_string()));
                }
                rows
            };
            let meta = meta_table_name(project);
            let mdef = TableDefinition::<&str, &str>::new(meta.as_str());
            {
                let mut table = txn
                    .open_table(mdef)
                    .map_err(|e| format!("redb open meta {project}: {e}"))?;
                for (k, v) in &rows {
                    table
                        .insert(k.as_str(), v.as_str())
                        .map_err(|e| format!("redb migrate meta {project}: {e}"))?;
                }
            }
            let ldef = TableDefinition::<&str, &str>::new(legacy.as_str());
            txn.delete_table(ldef)
                .map_err(|e| format!("redb drop legacy meta {project}: {e}"))?;
        }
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

/// Частичная запись (#2507): обе таблицы в одной write-транзакции;
/// `value=None` значение не трогает, описание после trim пустое —
/// meta-строка удаляется.
fn put_entry_sync(
    db: &Database,
    project: &str,
    key: &SecretKey,
    value: Option<&SecretValue>,
    description: Option<&str>,
) -> UsecaseResult<(bool, Option<String>)> {
    let name = table_name(project);
    let meta_name = meta_table_name(project);
    let vdef = TableDefinition::<&str, &str>::new(name.as_str());
    let mdef = TableDefinition::<&str, &str>::new(meta_name.as_str());
    let txn = db
        .begin_write()
        .map_err(|e| io(format!("begin_write: {e}")))?;
    let (existed, description_after) = {
        let mut table = txn
            .open_table(vdef)
            .map_err(|e| io(format!("open_table {project}: {e}")))?;
        let existed = table
            .get(key.as_str())
            .map_err(|e| io(format!("get {project}: {e}")))?
            .is_some();
        // Отсутствие при value=None — в той же транзакции, что запись
        // meta: конкурентный delete не оставит описание-призрак (ревью).
        if value.is_none() && !existed {
            return Err(UsecaseError::SecretAbsent(format!(
                "{project}:{}",
                key.as_str()
            )));
        }
        if let Some(v) = value {
            table
                .insert(key.as_str(), v.as_str())
                .map_err(|e| io(format!("insert {project}: {e}")))?;
        }
        let mut meta = txn
            .open_table(mdef)
            .map_err(|e| io(format!("open_table meta {project}: {e}")))?;
        let description_after = match description {
            Some(desc) => {
                let trimmed = desc.trim();
                if trimmed.is_empty() {
                    meta.remove(key.as_str())
                        .map_err(|e| io(format!("remove meta {project}: {e}")))?;
                    None
                } else {
                    meta.insert(key.as_str(), trimmed)
                        .map_err(|e| io(format!("insert meta {project}: {e}")))?;
                    Some(trimmed.to_string())
                }
            }
            None => meta
                .get(key.as_str())
                .map_err(|e| io(format!("get meta {project}: {e}")))?
                .map(|g| g.value().to_string()),
        };
        (existed, description_after)
    };
    txn.commit().map_err(|e| io(format!("commit: {e}")))?;
    Ok((existed, description_after))
}

fn list_entries_sync(db: &Database, project: &str) -> UsecaseResult<Vec<SecretEntry>> {
    let name = table_name(project);
    let meta_name = meta_table_name(project);
    let vdef = TableDefinition::<&str, &str>::new(name.as_str());
    let mdef = TableDefinition::<&str, &str>::new(meta_name.as_str());
    let txn = db
        .begin_read()
        .map_err(|e| io(format!("begin_read: {e}")))?;
    let descriptions: std::collections::HashMap<String, String> = {
        let meta = txn
            .open_table(mdef)
            .map_err(|e| io(format!("open_table meta {project}: {e}")))?;
        let range = meta
            .iter()
            .map_err(|e| io(format!("iter meta {project}: {e}")))?;
        let mut map = std::collections::HashMap::new();
        for entry in range {
            let (k, v) = entry.map_err(|e| io(format!("iter meta {project}: {e}")))?;
            map.insert(k.value().to_string(), v.value().to_string());
        }
        map
    };
    let table = txn
        .open_table(vdef)
        .map_err(|e| io(format!("open_table {project}: {e}")))?;
    let range = table
        .iter()
        .map_err(|e| io(format!("iter {project}: {e}")))?;
    let mut out = Vec::new();
    for entry in range {
        let (k, _v) = entry.map_err(|e| io(format!("iter {project}: {e}")))?;
        if let Some(parsed) = SecretKey::parse(k.value()) {
            let description = descriptions.get(k.value()).cloned();
            out.push(SecretEntry {
                key: parsed,
                description,
            });
        }
    }
    out.sort();
    Ok(out)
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
        // Описание сносится вместе со значением (#2507), той же транзакцией.
        let meta_name = meta_table_name(project);
        let mdef = TableDefinition::<&str, &str>::new(meta_name.as_str());
        let mut meta = txn
            .open_table(mdef)
            .map_err(|e| io(format!("open_table meta {project}: {e}")))?;
        meta.remove(key.as_str())
            .map_err(|e| io(format!("remove meta {project}: {e}")))?;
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

    async fn list_entries(&self, project: &str) -> UsecaseResult<Vec<SecretEntry>> {
        let db = self.db.clone();
        let project = project.to_string();
        tokio::task::spawn_blocking(move || list_entries_sync(&db, &project))
            .await
            .map_err(|e| io(format!("join list_entries: {e}")))?
    }

    async fn put_entry(
        &self,
        project: &str,
        key: &SecretKey,
        value: Option<&SecretValue>,
        description: Option<&str>,
    ) -> UsecaseResult<(bool, Option<String>)> {
        let db = self.db.clone();
        let project = project.to_string();
        let key = key.clone();
        let value = value.cloned();
        let description = description.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            put_entry_sync(&db, &project, &key, value.as_ref(), description.as_deref())
        })
        .await
        .map_err(|e| io(format!("join put_entry: {e}")))?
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

    /// #2507 срез 1: meta переживает переоткрытие, snapshot её не видит,
    /// файл старого формата (только таблица значений) открывается.
    #[tokio::test]
    async fn meta_persists_and_old_format_opens() {
        let path = temp_path("meta");
        let key = SecretKey::parse("api_token").unwrap();
        {
            let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
            let v = SecretValue::new("значение-ловушка".into());
            store
                .put_entry("alpha", &key, Some(&v), Some(" токен стенда "))
                .await
                .unwrap();
            let snap = store.values_snapshot().await.unwrap();
            assert_eq!(snap.len(), 1, "snapshot видит только значения: {snap:?}");
            assert!(!snap.iter().any(|x| x.as_str().contains("токен стенда")));
        }
        {
            let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
            let entries = store.list_entries("alpha").await.unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].description.as_deref(), Some("токен стенда"));
            assert_eq!(store.list_entries("beta").await.unwrap().len(), 0);
            // Очистка описания пустой строкой после trim.
            store
                .put_entry("alpha", &key, None, Some("   "))
                .await
                .unwrap();
            assert_eq!(
                store.list_entries("alpha").await.unwrap()[0].description,
                None
            );
            store.delete("alpha", &key).await.unwrap();
            assert_eq!(store.list_entries("alpha").await.unwrap().len(), 0);
        }
        let _ = std::fs::remove_file(&path);

        // Старый формат: файл создан сырым redb только с таблицей значений.
        let old_path = temp_path("oldfmt");
        {
            let db = redb::Builder::new().create(&old_path).unwrap();
            let txn = db.begin_write().unwrap();
            let def = TableDefinition::<&str, &str>::new("secrets_alpha");
            {
                let mut t = txn.open_table(def).unwrap();
                t.insert("legacy_key", "старое-значение").unwrap();
            }
            txn.commit().unwrap();
            drop(db);
        }
        let store = RedbSecretStore::open(&old_path, 16 * 1024 * 1024, projects()).unwrap();
        let lk = SecretKey::parse("legacy_key").unwrap();
        assert_eq!(
            store.get("alpha", &lk).await.unwrap().unwrap().as_str(),
            "старое-значение"
        );
        let entries = store.list_entries("alpha").await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].description, None);
        let _ = std::fs::remove_file(&old_path);
    }

    /// #2507 ревью (Common): проекты `x` и `meta_x` не делят таблицы —
    /// значение meta_x не протекает описанием в список проекта x.
    #[tokio::test]
    async fn meta_prefix_collision_projects_are_isolated() {
        let path = temp_path("collision");
        let key = SecretKey::parse("api_token").unwrap();
        let store = RedbSecretStore::open(
            &path,
            16 * 1024 * 1024,
            vec!["x".to_string(), "meta_x".to_string()],
        )
        .unwrap();
        store
            .put("meta_x", &key, &SecretValue::new("значение-meta-x".into()))
            .await
            .unwrap();
        let v = SecretValue::new("значение-x".into());
        let (existed, desc) = store
            .put_entry("x", &key, Some(&v), Some("описание-x"))
            .await
            .unwrap();
        assert!(!existed);
        assert_eq!(desc.as_deref(), Some("описание-x"));
        let entries_x = store.list_entries("x").await.unwrap();
        assert_eq!(entries_x[0].description.as_deref(), Some("описание-x"));
        let entries_mx = store.list_entries("meta_x").await.unwrap();
        assert_eq!(entries_mx.len(), 1);
        assert_eq!(
            entries_mx[0].description, None,
            "значение meta_x не описание"
        );
        assert_eq!(
            store.get("meta_x", &key).await.unwrap().unwrap().as_str(),
            "значение-meta-x"
        );
        let snap = store.values_snapshot().await.unwrap();
        assert_eq!(
            snap.len(),
            2,
            "snapshot: оба значения, без описаний: {snap:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// #2507 ревью (Common): legacy meta-таблица первой редакции
    /// мигрирует в desc_secrets_* при открытии и сносится; описания целы.
    #[tokio::test]
    async fn legacy_meta_table_migrates_on_open() {
        let path = temp_path("legacy-meta");
        {
            let db = redb::Builder::new().create(&path).unwrap();
            let txn = db.begin_write().unwrap();
            {
                let def = TableDefinition::<&str, &str>::new("secrets_alpha");
                let mut t = txn.open_table(def).unwrap();
                t.insert("api_token", "значение-a").unwrap();
            }
            {
                let def = TableDefinition::<&str, &str>::new("secrets_meta_alpha");
                let mut t = txn.open_table(def).unwrap();
                t.insert("api_token", "старое описание").unwrap();
            }
            txn.commit().unwrap();
            drop(db);
        }
        let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
        let entries = store.list_entries("alpha").await.unwrap();
        assert_eq!(entries[0].description.as_deref(), Some("старое описание"));
        drop(store);
        {
            let db = redb::Database::open(&path).unwrap();
            let txn = db.begin_read().unwrap();
            use redb::TableHandle;
            let names: Vec<String> = txn
                .list_tables()
                .unwrap()
                .map(|h| h.name().to_string())
                .collect();
            assert!(
                !names.iter().any(|n| n == "secrets_meta_alpha"),
                "legacy-таблица снесена: {names:?}"
            );
            assert!(names.iter().any(|n| n == "desc_secrets_alpha"), "{names:?}");
        }
        let _ = std::fs::remove_file(&path);
    }

    /// #2507 ревью (Low): конкурентный delete между проверкой и записью
    /// не воскрешает описание-призрак при пересоздании ключа.
    #[tokio::test]
    async fn absent_put_entry_leaves_no_ghost_description() {
        let path = temp_path("ghost");
        let store = RedbSecretStore::open(&path, 16 * 1024 * 1024, projects()).unwrap();
        let key = SecretKey::parse("api_token").unwrap();
        let v = SecretValue::new("значение-a".into());
        store
            .put_entry("alpha", &key, Some(&v), Some("описание"))
            .await
            .unwrap();
        store.delete("alpha", &key).await.unwrap();
        let err = store.put_entry("alpha", &key, None, Some("призрак")).await;
        assert!(
            matches!(err, Err(UsecaseError::SecretAbsent(_))),
            "absent: {err:?}"
        );
        store.put("alpha", &key, &v).await.unwrap();
        assert_eq!(
            store.list_entries("alpha").await.unwrap()[0].description,
            None,
            "призрак не воскрес"
        );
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

//! Общий мемори-носитель секретов для тестов обоих контуров (#2507
//! ревью): usecase-тесты и серверный test_support делят одну
//! реализацию вместо байт-в-байт копий. В прод-сборку не попадает:
//! только cfg(test) / feature test-support.

use crate::error::{UsecaseError, UsecaseResult};
use crate::secrets::SecretStore;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Mutex;
use uwuwu_domain::{SecretEntry, SecretKey, SecretValue};

#[derive(Default)]
pub struct MemSecretStore {
    data: Mutex<HashMap<(String, String), String>>,
    meta: Mutex<HashMap<(String, String), String>>,
}

#[async_trait]
impl SecretStore for MemSecretStore {
    async fn put(
        &self,
        project: &str,
        key: &SecretKey,
        value: &SecretValue,
    ) -> UsecaseResult<bool> {
        let mut map = self.data.lock().expect("mem lock");
        let existed = map.contains_key(&(project.into(), key.as_str().into()));
        map.insert((project.into(), key.as_str().into()), value.as_str().into());
        Ok(existed)
    }
    async fn get(&self, project: &str, key: &SecretKey) -> UsecaseResult<Option<SecretValue>> {
        let map = self.data.lock().expect("mem lock");
        Ok(map
            .get(&(project.into(), key.as_str().into()))
            .map(|v| SecretValue::new(v.clone())))
    }
    async fn delete(&self, project: &str, key: &SecretKey) -> UsecaseResult<bool> {
        let mut map = self.data.lock().expect("mem lock");
        let removed = map.remove(&(project.into(), key.as_str().into())).is_some();
        self.meta
            .lock()
            .expect("mem lock")
            .remove(&(project.into(), key.as_str().into()));
        Ok(removed)
    }
    async fn list_entries(&self, project: &str) -> UsecaseResult<Vec<SecretEntry>> {
        let descriptions: Vec<(String, Option<String>)> = self
            .list_keys(project)
            .await?
            .into_iter()
            .map(|k| {
                let d = self
                    .meta
                    .lock()
                    .expect("mem lock")
                    .get(&(project.into(), k.as_str().into()))
                    .cloned();
                (k.as_str().to_string(), d)
            })
            .collect();
        let mut out: Vec<SecretEntry> = descriptions
            .into_iter()
            .filter_map(|(k, description)| {
                SecretKey::parse(&k).map(|key| SecretEntry { key, description })
            })
            .collect();
        out.sort();
        Ok(out)
    }
    async fn put_entry(
        &self,
        project: &str,
        key: &SecretKey,
        value: Option<&SecretValue>,
        description: Option<&str>,
    ) -> UsecaseResult<(bool, Option<String>)> {
        let id = (project.to_string(), key.as_str().to_string());
        let existed = self.data.lock().expect("mem lock").contains_key(&id);
        // Атомарность с редб-адаптером: проверка существования — здесь,
        // до записи meta (TOCTOU призрака, ревью #2507).
        if value.is_none() && !existed {
            return Err(UsecaseError::SecretAbsent(format!(
                "{project}:{}",
                key.as_str()
            )));
        }
        if let Some(v) = value {
            self.data
                .lock()
                .expect("mem lock")
                .insert(id.clone(), v.as_str().to_string());
        }
        let description_after = match description {
            Some(d) => {
                let trimmed = d.trim();
                let mut meta = self.meta.lock().expect("mem lock");
                if trimmed.is_empty() {
                    meta.remove(&id);
                    None
                } else {
                    meta.insert(id, trimmed.to_string());
                    Some(trimmed.to_string())
                }
            }
            None => self.meta.lock().expect("mem lock").get(&id).cloned(),
        };
        Ok((existed, description_after))
    }
    async fn list_keys(&self, project: &str) -> UsecaseResult<Vec<SecretKey>> {
        let map = self.data.lock().expect("mem lock");
        let mut keys: Vec<SecretKey> = map
            .keys()
            .filter(|(p, _)| p == project)
            .filter_map(|(_, k)| SecretKey::parse(k))
            .collect();
        keys.sort();
        Ok(keys)
    }
    async fn values_snapshot(&self) -> UsecaseResult<Vec<SecretValue>> {
        let map = self.data.lock().expect("mem lock");
        Ok(map.values().map(|v| SecretValue::new(v.clone())).collect())
    }
}

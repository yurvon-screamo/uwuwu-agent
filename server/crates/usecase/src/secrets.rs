//! Хранилище секретов (#1892): порт носителя и юзкейс.
//!
//! Изоляция — бакет на проект: порт принимает проект из конфига сервера;
//! неизвестный проект юзкейс отвергает до носителя. Значения наружу —
//! только `get` вызывающему (MCP-слой); `values_snapshot` — для контура
//! редакции `session_export`. Тексты ошибок несут project/key, не значение.

use crate::error::{UsecaseError, UsecaseResult};
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::Arc;
use uwuwu_domain::{SecretKey, SecretValue};

/// Носитель секретов: одна таблица `secrets_<project>` на проект.
#[async_trait]
pub trait SecretStore: Send + Sync {
    /// Запись значения; `true` — ключ уже существовал (перезапись).
    async fn put(&self, project: &str, key: &SecretKey, value: &SecretValue)
        -> UsecaseResult<bool>;
    async fn get(&self, project: &str, key: &SecretKey) -> UsecaseResult<Option<SecretValue>>;
    /// Удаление: `true` — ключ был и удалён.
    async fn delete(&self, project: &str, key: &SecretKey) -> UsecaseResult<bool>;
    async fn list_keys(&self, project: &str) -> UsecaseResult<Vec<SecretKey>>;
    /// Текущие значения всех бакетов — только для редакции экспорта.
    async fn values_snapshot(&self) -> UsecaseResult<Vec<SecretValue>>;
}

/// Живой носитель, отсутствие секции или битый файл: громкий отказ тулов,
/// сервер при этом работает (прецеденты — Missing у blob-канала и битый
/// файл oauth-clients у бута; здесь файл не перезаписывается).
enum SecretsBackend {
    Ready(Arc<dyn SecretStore>),
    Missing,
    Broken(String),
}

pub struct SecretsUseCase {
    backend: SecretsBackend,
    projects: HashSet<String>,
}

impl SecretsUseCase {
    pub fn ready(store: Arc<dyn SecretStore>, projects: Vec<String>) -> Self {
        Self {
            backend: SecretsBackend::Ready(store),
            projects: projects.into_iter().collect(),
        }
    }

    /// Секции `[secrets]` в конфиге нет — тулы отказывают громко.
    pub fn missing(projects: Vec<String>) -> Self {
        Self {
            backend: SecretsBackend::Missing,
            projects: projects.into_iter().collect(),
        }
    }

    /// Файл хранилища не открылся: сервер стартует, тулы отказывают,
    /// файл не перезаписывается (гард единственной копии, план #1892 §1).
    pub fn broken(reason: String, projects: Vec<String>) -> Self {
        Self {
            backend: SecretsBackend::Broken(reason),
            projects: projects.into_iter().collect(),
        }
    }

    fn store(&self) -> UsecaseResult<&Arc<dyn SecretStore>> {
        match &self.backend {
            SecretsBackend::Ready(store) => Ok(store),
            SecretsBackend::Missing => Err(UsecaseError::SecretsNotConfigured(
                "нет секции [secrets] в конфиге сервера".into(),
            )),
            SecretsBackend::Broken(reason) => Err(UsecaseError::SecretIo(format!(
                "store unavailable: {reason}"
            ))),
        }
    }

    /// Проект обязан быть в `[[project]]` загруженного конфига; пустой —
    /// тоже отказ: дефолт диспетчера к секретам не применяется (план §1).
    fn project(&self, project: &str) -> UsecaseResult<()> {
        let project = project.trim();
        if project.is_empty() || !self.projects.contains(project) {
            return Err(UsecaseError::SecretUnknownProject(if project.is_empty() {
                "<empty>".to_string()
            } else {
                project.to_string()
            }));
        }
        Ok(())
    }

    pub async fn put(
        &self,
        project: &str,
        key: &SecretKey,
        value: &SecretValue,
    ) -> UsecaseResult<bool> {
        self.project(project)?;
        self.store()?.put(project.trim(), key, value).await
    }

    pub async fn get(&self, project: &str, key: &SecretKey) -> UsecaseResult<Option<SecretValue>> {
        self.project(project)?;
        self.store()?.get(project.trim(), key).await
    }

    pub async fn delete(&self, project: &str, key: &SecretKey) -> UsecaseResult<bool> {
        self.project(project)?;
        self.store()?.delete(project.trim(), key).await
    }

    pub async fn list_keys(&self, project: &str) -> UsecaseResult<Vec<SecretKey>> {
        self.project(project)?;
        self.store()?.list_keys(project.trim()).await
    }

    /// Набор значений для редакции: пустой при отсутствии носителя —
    /// редакция деградирует в пропуск текста, а не в отказ экспорта.
    pub async fn values_snapshot(&self) -> Vec<SecretValue> {
        let Ok(store) = self.store() else {
            return Vec::new();
        };
        store.values_snapshot().await.unwrap_or_default()
    }
}

/// Редакция текста по набору значений: каждое непустое значение заменяется
/// `<redacted>`; сначала длинные — чтобы короткое значение не срезало
/// внутри длинного. Значения длиной меньше 1 не редактируются (пустая
/// строка замазала бы всё).
pub fn redact_values(text: &str, values: &[SecretValue]) -> String {
    let mut needles: Vec<&str> = values
        .iter()
        .map(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    needles.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for needle in needles {
        out = out.replace(needle, "<redacted>");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemStore {
        data: Mutex<HashMap<(String, String), String>>,
    }

    #[async_trait]
    impl SecretStore for MemStore {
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
            Ok(map.remove(&(project.into(), key.as_str().into())).is_some())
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

    fn key(s: &str) -> SecretKey {
        SecretKey::parse(s).expect("fixture key")
    }

    #[tokio::test]
    async fn unknown_and_empty_project_refused_before_store() {
        let uc = SecretsUseCase::ready(Arc::new(MemStore::default()), vec!["uwuwu".to_string()]);
        let v = SecretValue::new("x".into());
        assert!(matches!(
            uc.put("nope", &key("k"), &v).await,
            Err(UsecaseError::SecretUnknownProject(_))
        ));
        assert!(matches!(
            uc.put("", &key("k"), &v).await,
            Err(UsecaseError::SecretUnknownProject(_))
        ));
        assert!(uc.get("uwuwu", &key("k")).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn missing_backend_refuses_loudly() {
        let uc = SecretsUseCase::missing(vec!["uwuwu".to_string()]);
        assert!(matches!(
            uc.get("uwuwu", &key("k")).await,
            Err(UsecaseError::SecretsNotConfigured(_))
        ));
        assert!(uc.values_snapshot().await.is_empty());
    }

    #[tokio::test]
    async fn projects_are_isolated() {
        let uc = SecretsUseCase::ready(
            Arc::new(MemStore::default()),
            vec!["a".to_string(), "b".to_string()],
        );
        assert!(!uc
            .put("a", &key("k"), &SecretValue::new("va".into()))
            .await
            .unwrap());
        assert!(uc
            .put("a", &key("k"), &SecretValue::new("va2".into()))
            .await
            .unwrap());
        assert!(uc.get("b", &key("k")).await.unwrap().is_none());
        assert_eq!(
            uc.get("a", &key("k")).await.unwrap().unwrap().as_str(),
            "va2"
        );
    }

    #[test]
    fn redaction_replaces_longest_first_and_skips_empty() {
        let values = vec![
            SecretValue::new("короткое".into()),
            SecretValue::new("короткое-длинное-значение".into()),
            SecretValue::new(String::new()),
        ];
        let out = redact_values("a короткое-длинное-значение b короткое c", &values);
        assert_eq!(out, "a <redacted> b <redacted> c");
        assert_eq!(redact_values("текст", &[]), "текст");
    }
}

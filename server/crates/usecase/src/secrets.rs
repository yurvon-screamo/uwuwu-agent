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
use uwuwu_domain::{SecretEntry, SecretKey, SecretValue};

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
    /// Ключи с описаниями (#2507), сортировка по ключу; значения нет.
    async fn list_entries(&self, project: &str) -> UsecaseResult<Vec<SecretEntry>>;
    /// Частичная запись (#2507): `None` — поле не трогать; описание
    /// после trim пустое — очистить. `true` — ключ уже существовал.
    async fn put_entry(
        &self,
        project: &str,
        key: &SecretKey,
        value: Option<&SecretValue>,
        description: Option<&str>,
    ) -> UsecaseResult<bool>;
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
            SecretsBackend::Broken(reason) => Err(UsecaseError::SecretsBroken(format!(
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

    /// Записи списка с описаниями (#2507): значений в ответе нет
    /// по типу `SecretEntry`.
    pub async fn list_entries(&self, project: &str) -> UsecaseResult<Vec<SecretEntry>> {
        self.project(project)?;
        self.store()?.list_entries(project.trim()).await
    }

    /// Частичная запись (#2507): `value=None` на отсутствующий ключ —
    /// `SecretAbsent` (проверка существования здесь, до записи);
    /// `description` — как в порте стора.
    pub async fn put_entry(
        &self,
        project: &str,
        key: &SecretKey,
        value: Option<&SecretValue>,
        description: Option<&str>,
    ) -> UsecaseResult<bool> {
        self.project(project)?;
        let project = project.trim();
        if value.is_none() && self.store()?.get(project, key).await?.is_none() {
            return Err(UsecaseError::SecretAbsent(format!(
                "{project}:{}",
                key.as_str()
            )));
        }
        self.store()?
            .put_entry(project, key, value, description)
            .await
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

    /// Парсер ключа через нативную ошибку юзкейса: единственный
    /// конструктор `SecretBadKey` (текст — сырой ключ, не значение).
    pub fn parse_key(raw: &str) -> UsecaseResult<SecretKey> {
        SecretKey::parse(raw).ok_or_else(|| {
            UsecaseError::SecretBadKey(format!("{} (1-128 chars, no / : space ` | #)", raw.trim()))
        })
    }

    /// Набор значений для редакции: пустой при отсутствии носителя —
    /// редакция деградирует в пропуск текста, а не в отказ экспорта,
    /// но деградация обязана быть громкой (warn-event, #1892 review):
    /// тихий пропуск при нездоровом сторе отключал бы контур молча.
    pub async fn values_snapshot(&self) -> Vec<SecretValue> {
        let store = match self.store() {
            Ok(store) => store,
            Err(e) => {
                tracing::warn!(
                    event = "secrets.snapshot_degraded",
                    error = %e,
                    "снапшот значений пуст: редакция session_export пропущена"
                );
                return Vec::new();
            }
        };
        match store.values_snapshot().await {
            Ok(values) => values,
            Err(e) => {
                tracing::warn!(
                    event = "secrets.snapshot_degraded",
                    error = %e,
                    "снапшот значений пуст: редакция session_export пропущена"
                );
                Vec::new()
            }
        }
    }
}

/// Индекс значений по первому байту, каждое ведро — по убыванию длины:
/// на позиции сначала пробуется самый длинный кандидат (#1892 review).
fn needle_index(values: &[SecretValue]) -> std::collections::HashMap<u8, Vec<&str>> {
    let mut index: std::collections::HashMap<u8, Vec<&str>> = std::collections::HashMap::new();
    for value in values {
        let needle = value.as_str();
        // Пустые пропускаются: пустая строка замазала бы весь текст.
        if needle.is_empty() {
            continue;
        }
        index.entry(needle.as_bytes()[0]).or_default().push(needle);
    }
    for bucket in index.values_mut() {
        bucket.sort_by_key(|n| std::cmp::Reverse(n.len()));
    }
    index
}

/// Редакция одним проходом по тексту: индекс по первому байту значения,
/// совпадение — самое длинное в ведре позиции; отсутствующие значения
/// не сканируют суффикс — кандидат проверяется только при совпадении
/// первого байта. Стоимость — размер текста плюс совпадения, а не
/// «число значений × размер текста» (замер ревью, раунд 2: прежняя
/// реализация `find` по всем значениям была в десятки раз дороже).
/// Инвариант срезов: курсор идёт по байтам, но совпадение может начаться
/// только на границе символа — первый байт валидного значения никогда
/// не continuation-байт (0x80–0xBF), поэтому `&text[mark..at]` всегда
/// режется по границам символов.
pub fn redact_values(text: &str, values: &[SecretValue]) -> String {
    let index = needle_index(values);
    if index.is_empty() || text.is_empty() {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut mark = 0;
    let mut at = 0;
    while at < bytes.len() {
        let hit = index.get(&bytes[at]).and_then(|bucket| {
            bucket
                .iter()
                .find(|n| bytes[at..].starts_with(n.as_bytes()))
        });
        match hit {
            Some(needle) => {
                out.push_str(&text[mark..at]);
                out.push_str("<redacted>");
                at += needle.len();
                mark = at;
            }
            None => at += 1,
        }
    }
    out.push_str(&text[mark..]);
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
        meta: Mutex<HashMap<(String, String), String>>,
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
        ) -> UsecaseResult<bool> {
            let id = (project.to_string(), key.as_str().to_string());
            let existed = self.data.lock().expect("mem lock").contains_key(&id);
            if let Some(v) = value {
                self.data
                    .lock()
                    .expect("mem lock")
                    .insert(id.clone(), v.as_str().to_string());
            }
            if let Some(d) = description {
                let mut meta = self.meta.lock().expect("mem lock");
                let trimmed = d.trim();
                if trimmed.is_empty() {
                    meta.remove(&id);
                } else {
                    meta.insert(id, trimmed.to_string());
                }
            }
            Ok(existed)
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

    /// #2507 срез 1: частичная запись — `value=None` на отсутствующий
    /// ключ это `SecretAbsent`; на существующий меняет только описание.
    #[tokio::test]
    async fn put_entry_partial_semantics() {
        let uc = SecretsUseCase::ready(Arc::new(MemStore::default()), vec!["uwuwu".into()]);
        assert!(matches!(
            uc.put_entry("uwuwu", &key("k"), None, Some("описание"))
                .await,
            Err(UsecaseError::SecretAbsent(_))
        ));
        let v = SecretValue::new("значение-ловушка".into());
        assert!(!uc
            .put_entry("uwuwu", &key("k"), Some(&v), Some(" описание "))
            .await
            .unwrap());
        assert!(uc
            .put_entry("uwuwu", &key("k"), None, Some("новое"))
            .await
            .unwrap());
        assert_eq!(
            uc.get("uwuwu", &key("k")).await.unwrap().unwrap().as_str(),
            "значение-ловушка"
        );
        let entries = uc.list_entries("uwuwu").await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].description.as_deref(), Some("новое"));
        // Пустое описание после trim очищает meta.
        uc.put_entry("uwuwu", &key("k"), None, Some("  "))
            .await
            .unwrap();
        assert_eq!(uc.list_entries("uwuwu").await.unwrap()[0].description, None);
    }

    /// #2507: битый бэкенд — отдельный класс `SecretsBroken` (REST 503),
    /// а не общий `SecretIo`.
    #[tokio::test]
    async fn broken_backend_is_secrets_broken() {
        let uc = SecretsUseCase::broken("redb open: не redb".into(), vec!["uwuwu".into()]);
        assert!(matches!(
            uc.get("uwuwu", &key("k")).await,
            Err(UsecaseError::SecretsBroken(_))
        ));
        assert!(matches!(
            uc.list_entries("uwuwu").await,
            Err(UsecaseError::SecretsBroken(_))
        ));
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
        // Смежные значения одним проходом подряд.
        let pair = vec![SecretValue::new("ab".into()), SecretValue::new("cd".into())];
        assert_eq!(redact_values("xab-cd-y", &pair), "x<redacted>-<redacted>-y");
    }
}

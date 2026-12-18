//! Blob-канал (#1292): файлы агентов → приватный S3-бакет (Railway Bucket),
//! ссылки — presigned GET с потолком SigV4 (7 суток). Носитель — порт
//! (`BlobStore`); юзкейс держит инварианты лимита, санитайза имени и
//! дедуп-ключа; домен — структуру ключа (`BlobKey`).

use crate::error::{UsecaseError, UsecaseResult};
use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use uuid::Uuid;
use uwuwu_domain::BlobKey;

/// Поток чанков объекта (#2484): отдача и confirm-чтение не
/// материализуют файл целиком в память.
pub type BlobStream = Pin<Box<dyn Stream<Item = UsecaseResult<Bytes>> + Send>>;

/// Лимиты хранилища — `[blob]` загруженного конфига (uwuwu#1798).
/// Единственный источник — типизированный `Config`, второго слоя нет.
#[derive(Debug, Clone)]
pub struct BlobLimits {
    pub max_bytes: usize,
    pub presign_ttl_secs: u64,
    pub presign_put_ttl_secs: u64,
    /// Кап нативных вложений (#2374): отдельный от текстового `max_bytes`
    /// — вложения возят произвольные файлы до 100 МиБ, текстовые блобы
    /// остаются на старом капе.
    pub attachment_max_bytes: usize,
    /// TTL висячих/pending вложений до GC (#2484): секунды, 0 — выключено.
    pub attachment_gc_ttl_secs: u64,
}

#[cfg(test)]
pub(crate) fn test_blob_limits() -> BlobLimits {
    BlobLimits {
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: 7 * 24 * 60 * 60,
        presign_put_ttl_secs: 5 * 60,
        attachment_max_bytes: 100 * 1024 * 1024,
        attachment_gc_ttl_secs: 604_800,
    }
}

/// Цель вложения: проект обязателен (сегмент ключа), задача опциональна
/// (без неё сегмент `misc` — вложения к докам вики и пр.).
pub struct BlobPlace {
    pub project: String,
    pub task: Option<u64>,
    pub filename: String,
}

/// Ручной стрим чанков для дефолтной реализации `open_stream` и тестов:
/// без зависимости usecase от futures-util.
pub struct ChunksStream {
    chunks: VecDeque<UsecaseResult<Bytes>>,
}

impl ChunksStream {
    pub(crate) fn once(chunk: UsecaseResult<Bytes>) -> BlobStream {
        Box::pin(Self {
            chunks: VecDeque::from([chunk]),
        })
    }

    pub(crate) fn from_chunks(chunks: Vec<UsecaseResult<Bytes>>) -> BlobStream {
        Box::pin(Self {
            chunks: chunks.into(),
        })
    }

    /// Публичный конструктор чанкового стрима для носителей-фейков
    /// композиционного корня (#2484, стенд/тесты сервера).
    pub fn chunk_stream(chunks: Vec<UsecaseResult<Bytes>>) -> BlobStream {
        Self::from_chunks(chunks)
    }
}

impl Stream for ChunksStream {
    type Item = UsecaseResult<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.chunks.pop_front())
    }
}

/// S3-носитель blob-канала: запись/чтение объекта + локальная presign-подпись.
#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: &BlobKey, content_type: &str, bytes: &[u8]) -> UsecaseResult<()>;
    /// Чтение байтов по ключу: серверный приём текста из blob-канала
    /// (`task_comment`/`task_body`), без presigned GET вовне.
    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>>;
    /// Чтение с явным капом (#2374): путь вложений 20–100 МиБ не должен
    /// упираться в текстовый `max_bytes` адаптера. Дефолт — через `get`
    /// с пост-проверкой (фейки и мелкие носители); прод-адаптер
    /// переопределяет потоковым чтением под кап до буферизации.
    async fn get_bounded(&self, key: &BlobKey, max: usize) -> UsecaseResult<Vec<u8>> {
        let bytes = self.get(key).await?;
        if bytes.len() > max {
            return Err(UsecaseError::BlobTooBig(format!(
                "get {}: {} bytes over the {} limit",
                key.as_str(),
                bytes.len(),
                max
            )));
        }
        Ok(bytes)
    }
    /// Потоковое чтение под кап (#2484): объявленная длина (если
    /// известна) и чанки без материализации объекта целиком. Дефолт —
    /// через `get_bounded` одним чанком (фейки и мелкие носители);
    /// прод-адаптер переопределяет настоящим стримингом транспорта.
    async fn open_stream(
        &self,
        key: &BlobKey,
        max: usize,
    ) -> UsecaseResult<(Option<u64>, BlobStream)> {
        let bytes = self.get_bounded(key, max).await?;
        let declared = bytes.len() as u64;
        Ok((Some(declared), ChunksStream::once(Ok(Bytes::from(bytes)))))
    }
    /// Размер объекта без чтения байтов (#2374, confirm до чтения под
    /// sha256): None — объекта нет.
    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>>;
    /// Удаление объекта (#2374, oversize при confirm).
    async fn delete(&self, key: &BlobKey) -> UsecaseResult<()>;
    /// Presign — локальная подпись, сетевых вызовов нет: URL на
    /// несуществующий ключ вернётся успешно (упадёт 403 при открытии).
    fn presign_get_url(&self, key: &BlobKey) -> String;
    /// Presigned PUT ровно на этот ключ: агент заливает байты напрямую,
    /// сервер их не видит. Content-Type входит в подпись.
    fn presign_put_url(&self, key: &BlobKey, content_type: &str) -> String;
}

/// Квитанция blob_put: ключ + ссылка + фактический content-type/размер.
#[derive(Debug)]
pub struct BlobPutReceipt {
    pub key: String,
    pub url: String,
    pub content_type: String,
    pub size: usize,
}

/// Квитанция резервирования: ключ и обе подписи, байты ещё не залиты.
#[derive(Debug)]
pub struct BlobReserveReceipt {
    pub key: String,
    pub put_url: String,
    pub url: String,
    pub content_type: String,
    pub put_ttl_secs: u64,
}

/// Живой носитель или перечень недостающих env — громкий отказ (ADR-010):
/// вызов тулов без конфига возвращает перечень, не тихую слепоту.
enum BlobBackend {
    Ready(Arc<dyn BlobStore>),
    Missing(Vec<String>),
}

pub struct BlobUseCase {
    backend: BlobBackend,
    limits: BlobLimits,
}

impl BlobUseCase {
    pub fn ready(store: Arc<dyn BlobStore>, limits: BlobLimits) -> Self {
        Self {
            backend: BlobBackend::Ready(store),
            limits,
        }
    }

    pub fn missing(env_names: Vec<String>, limits: BlobLimits) -> Self {
        Self {
            backend: BlobBackend::Missing(env_names),
            limits,
        }
    }

    /// Срок GET-подписи для текста квитанций — из `[blob]`.
    pub fn presign_ttl_secs(&self) -> u64 {
        self.limits.presign_ttl_secs
    }

    /// Живой носитель наружу (#2374): нативный контур вложений делит
    /// тот же бакет, что текстовые блобы, — второй сборки S3 не нужно.
    pub fn store_arc(&self) -> Option<Arc<dyn BlobStore>> {
        match &self.backend {
            BlobBackend::Ready(store) => Some(store.clone()),
            BlobBackend::Missing(_) => None,
        }
    }

    /// Лимиты наружу (#2374): кап вложений и TTL presigned PUT читает
    /// usecase вложений из той же сборки.
    pub fn limits(&self) -> BlobLimits {
        self.limits.clone()
    }

    fn store(&self) -> UsecaseResult<&Arc<dyn BlobStore>> {
        match &self.backend {
            BlobBackend::Ready(store) => Ok(store),
            BlobBackend::Missing(names) => Err(UsecaseError::BlobNotConfigured(format!(
                "set the variables: {}",
                names.join(", ")
            ))),
        }
    }

    /// place: лимит → санитайз имени → дедуп-ключ → put → presign.
    /// Повторный put тех же байтов даёт тот же ключ (идемпотентно).
    pub async fn place(&self, target: &BlobPlace, bytes: &[u8]) -> UsecaseResult<BlobPutReceipt> {
        let store = self.store()?;
        let max_bytes = self.limits.max_bytes;
        if bytes.len() > max_bytes {
            return Err(UsecaseError::BlobTooBig(format!(
                "{} bytes over the {} limit ([blob] max_bytes)",
                bytes.len(),
                max_bytes
            )));
        }
        let sha8 = sha8_hex(bytes);
        let (key, name) = build_key(target, &sha8)?;
        let content_type = content_type_for(&name);
        store.put(&key, &content_type, bytes).await?;
        let url = store.presign_get_url(&key);
        Ok(BlobPutReceipt {
            key: key.as_str().to_string(),
            url,
            content_type,
            size: bytes.len(),
        })
    }

    /// Резервирование ключа под прямую заливку: байты не приходят в тул,
    /// поэтому дедуп по sha8 невозможен — каждый вызов даёт свежий UUID.
    pub fn reserve(&self, target: &BlobPlace) -> UsecaseResult<BlobReserveReceipt> {
        let store = self.store()?;
        let upload_id = Uuid::new_v4().to_string();
        let (key, name) = build_key(target, &upload_id)?;
        let content_type = content_type_for(&name);
        Ok(BlobReserveReceipt {
            put_url: store.presign_put_url(&key, &content_type),
            url: store.presign_get_url(&key),
            key: key.as_str().to_string(),
            content_type,
            put_ttl_secs: self.limits.presign_put_ttl_secs,
        })
    }

    /// Переподпись истёкшей ссылки по ключу. Носитель не правит — замену
    /// URL в теле/комменте/доке делает агент текстовыми тулами.
    pub fn fresh_url(&self, key: &BlobKey) -> UsecaseResult<String> {
        Ok(self.store()?.presign_get_url(key))
    }

    /// Приём текста из blob-канала: ключ → байты → UTF-8. Байты грузятся
    /// сервером, а не через контекст агента; лимит и гард ключа — те же,
    /// что у put-пути. Отказ громкий: неверный ключ, нет объекта, не UTF-8,
    /// пустой объект. Последнее критично для task_body: пустая строка там
    /// означает «явно очистить тело», а пустой файл или потерянный
    /// --data-binary — это промах, а не намерение (#1915, High-ревью).
    pub async fn read_text(&self, key: &str) -> UsecaseResult<String> {
        let store = self.store()?;
        let key = BlobKey::parse_read(key).ok_or_else(|| {
            UsecaseError::BlobBadKey(format!("the text blob key failed the guard: {key}"))
        })?;
        let bytes = store.get(&key).await?;
        let max_bytes = self.limits.max_bytes;
        if bytes.len() > max_bytes {
            return Err(UsecaseError::BlobTooBig(format!(
                "{} bytes over the {} limit ([blob] max_bytes)",
                bytes.len(),
                max_bytes
            )));
        }
        let text = String::from_utf8(bytes).map_err(|e| {
            UsecaseError::Blob(format!("text blob {} is not UTF-8: {e}", key.as_str()))
        })?;
        if text.trim().is_empty() {
            return Err(UsecaseError::Blob(format!(
                "text blob {} is empty or whitespace-only — refusing to publish empty \
                 content: an empty blob must not count as an explicit clear",
                key.as_str()
            )));
        }
        Ok(text)
    }
}

/// Чистка сырого имени файла в безопасный одно-компонентный вид:
/// сепараторы/control → '_', trim; вырожденное имя (пустое/`.`/`..`) —
/// None (фолбэк придумывает потребитель). Длина ограничена
/// `asset_name_max_bytes` из `[blob]` — запас до 255-байтового лимита
/// файловых систем с прицелом на префикс ключа. Контракт #1171,
/// переехал из бот-модуля в blob-канал (#2318 S1).
pub(crate) fn clean_asset_name(raw: Option<&str>) -> Option<String> {
    raw.map(|n| {
        n.chars()
            .map(|c| {
                if c == '/' || c == '\\' || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect::<String>()
            .trim()
            .to_string()
    })
    .filter(|n| !n.is_empty() && n != "." && n != "..")
    .map(|n| truncate_utf8(&n, crate::runtime_values::asset_name_max_bytes()))
}

/// Нормализация имени для ключа blob'а: чистое имя или фолбэк
/// `file-<stamp>.bin`.
pub(crate) fn normalize_asset_name(raw: Option<&str>, stamp: &str) -> String {
    clean_asset_name(raw).unwrap_or_else(|| format!("file-{stamp}.bin"))
}

/// Обрезка по границе UTF-8 символа (не байтом в середину кодпоинта).
fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Единый канон ключа для обоих режимов: `<project>/<task|misc>/<id>-<name>`.
/// Реюз санитайза #1171: сепараторы/control → '_', вырожденное имя →
/// фолбэк `file-<id>.bin`. `<id>` — sha8 байтов или UUID загрузки.
pub(crate) fn build_key(target: &BlobPlace, id: &str) -> UsecaseResult<(BlobKey, String)> {
    let name = normalize_asset_name(Some(&target.filename), id);
    let task_segment = target
        .task
        .map_or_else(|| "misc".to_string(), |n| n.to_string());
    let raw_key = format!("blobs/{}/{task_segment}/{id}-{name}", target.project.trim());
    let key = BlobKey::parse(&raw_key).ok_or_else(|| {
        UsecaseError::BlobBadKey(format!("the blob key failed the guard: {raw_key}"))
    })?;
    Ok((key, name))
}

/// Полный hex SHA-256 (#2374): справочный хэш вложения в метаданных.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Первые 8 hex SHA-256: дедуп-сегмент ключа (одинаковые байты → один ключ).
fn sha8_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// Content-Type по расширению: скриновый/доковый минимум, остальное —
/// octet-stream (браузер отдаёт на скачивание, не ломает рендер).
pub(crate) fn content_type_for(filename: &str) -> String {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "txt" | "md" => "text/plain",
        _ => "application/octet-stream",
    }
    .to_string()
}

#[cfg(test)]
#[path = "blobs_tests.rs"]
mod blobs_tests;

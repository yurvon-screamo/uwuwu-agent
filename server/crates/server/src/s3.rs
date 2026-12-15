//! S3-носители blob-канала (#1292): прод — Railway Bucket `uwuwu-server-data` (S3; rusty-s3 SigV4,
//! query-presign; reqwest — транспорт), e2e/пробы — память. Контракты
//! уровня носителя; тул-поверхность тестируется в api/tools_tests.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;

use async_trait::async_trait;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use uwuwu_domain::BlobKey;
use uwuwu_usecase::{BlobStore, UsecaseError, UsecaseResult};

#[cfg(test)]
use std::sync::Mutex;

/// Серверное чтение blob — новый сетевой вызов прямо на пути MCP-запроса.
/// Свой бюджет, отдельный от подписи PUT и от github-клиента (#1502):
/// молчащий эндпоинт не должен подвешивать вызов без предела (#1915).
pub(crate) const BLOB_GET_TIMEOUT: Duration = Duration::from_secs(30);

/// Срок подписи серверного GET: не зависит от `[blob] put_sign_ttl_secs`,
/// который настраивают под медленные аплоады (#1915, Low-ревью).
pub(crate) const BLOB_GET_SIGN_TTL: Duration = Duration::from_secs(60);

/// Имена env blob-канала: единый перечень для сборки в main и перечня
/// недостающих в громком отказе (`BlobNotConfigured`).
pub const S3_ENV_NAMES: [&str; 5] = [
    "UWUWU_S3_ENDPOINT",
    "UWUWU_S3_REGION",
    "UWUWU_S3_BUCKET",
    "UWUWU_S3_ACCESS_KEY",
    "UWUWU_S3_SECRET",
];

/// Значения env blob-канала: именованная сборка вместо позиционных
/// аргументов (ревью #1292 — перестановка позиций молча меняет семантику).
pub struct TigrisConfig {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret: String,
    /// Лимиты из `[blob]` загруженного конфига (uwuwu#1798).
    pub max_bytes: usize,
    pub presign_ttl_secs: u64,
    pub presign_put_ttl_secs: u64,
    pub put_sign_ttl_secs: u64,
    /// Кап вложений из `[blob] attachment_max_bytes` (#2374).
    pub attachment_max_bytes: usize,
    /// TTL GC вложений из `[blob] attachment_gc_ttl_secs` (#2484).
    pub attachment_gc_ttl_secs: u64,
}

/// Прод-носитель: приватный Railway Bucket `uwuwu-server-data` (ACL private). Анонимные
/// GET/HEAD/List = 403; доступ только по presigned-подписи.
#[derive(Debug)]
pub struct TigrisBlobStore {
    bucket: Bucket,
    credentials: Credentials,
    limits: uwuwu_usecase::BlobLimits,
    put_sign_ttl_secs: u64,
    client: reqwest::Client,
    /// Чтение стоит на пути MCP-запроса — отдельный клиент с бюджетом,
    /// чтобы медленная заливка put не диктовала таймаут чтения.
    get_client: reqwest::Client,
    /// Стриминг отдачи/confirm (#2484): только idle-read таймаут, без
    /// общего срока на всё тело — медленный клиент не обязан влезть
    /// в 30 секунд на 100 МиБ, а зависший носитель отсекается тишиной.
    stream_client: reqwest::Client,
}

impl TigrisBlobStore {
    /// Сборка из env-значений. Кривой endpoint/bucket — громкая ошибка:
    /// вызывающий распространяет её через Result бута (конвенция main),
    /// сервер не поднимается, но не паникует.
    pub fn new(config: TigrisConfig) -> Result<Self, String> {
        let endpoint = config
            .endpoint
            .parse()
            .map_err(|e| format!("UWUWU_S3_ENDPOINT: {e}"))?;
        let bucket = Bucket::new(
            endpoint,
            UrlStyle::VirtualHost,
            config.bucket,
            config.region,
        )
        .map_err(|e| format!("UWUWU_S3_BUCKET: {e}"))?;
        Ok(Self {
            bucket,
            credentials: Credentials::new(config.access_key, config.secret),
            limits: uwuwu_usecase::BlobLimits {
                max_bytes: config.max_bytes,
                presign_ttl_secs: config.presign_ttl_secs,
                presign_put_ttl_secs: config.presign_put_ttl_secs,
                attachment_max_bytes: config.attachment_max_bytes,
                attachment_gc_ttl_secs: config.attachment_gc_ttl_secs,
            },
            put_sign_ttl_secs: config.put_sign_ttl_secs,
            client: reqwest::Client::new(),
            get_client: reqwest::Client::builder()
                .timeout(BLOB_GET_TIMEOUT)
                .build()
                .map_err(|e| format!("UWUWU_S3_ENDPOINT: HTTP client: {e}"))?,
            stream_client: reqwest::Client::builder()
                .read_timeout(BLOB_GET_TIMEOUT)
                .build()
                .map_err(|e| format!("UWUWU_S3_ENDPOINT: HTTP stream client: {e}"))?,
        })
    }
}

#[async_trait]
impl BlobStore for TigrisBlobStore {
    async fn put(&self, key: &BlobKey, content_type: &str, bytes: &[u8]) -> UsecaseResult<()> {
        let mut action = self
            .bucket
            .put_object(Some(&self.credentials), key.as_str());
        action.headers_mut().insert("content-type", content_type);
        let url = action.sign(Duration::from_secs(self.put_sign_ttl_secs));
        let response = self
            .client
            .put(url)
            .header("content-type", content_type)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|e| UsecaseError::Blob(format!("put {}: {e}", key.as_str())))?;
        response
            .error_for_status()
            .map_err(|e| UsecaseError::Blob(format!("put {}: {e}", key.as_str())))?;
        Ok(())
    }

    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>> {
        self.get_bounded(key, self.limits.max_bytes).await
    }

    async fn get_bounded(&self, key: &BlobKey, max: usize) -> UsecaseResult<Vec<u8>> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key.as_str())
            .sign(BLOB_GET_SIGN_TTL);
        let response = self
            .get_client
            .get(url)
            .send()
            .await
            .map_err(|e| UsecaseError::Blob(format!("get {}: {e}", key.as_str())))?
            .error_for_status()
            .map_err(|e| UsecaseError::Blob(format!("get {}: {e}", key.as_str())))?;
        read_bounded(response, max, key.as_str()).await
    }

    async fn open_stream(
        &self,
        key: &BlobKey,
        max: usize,
    ) -> UsecaseResult<(Option<u64>, uwuwu_usecase::BlobStream)> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key.as_str())
            .sign(BLOB_GET_SIGN_TTL);
        let response = self
            .stream_client
            .get(url)
            .send()
            .await
            .map_err(|e| UsecaseError::Blob(format!("get {}: {e}", key.as_str())))?
            .error_for_status()
            .map_err(|e| UsecaseError::Blob(format!("get {}: {e}", key.as_str())))?;
        let declared = response.content_length();
        if declared.is_some_and(|d| d as usize > max) {
            return Err(UsecaseError::BlobTooBig(format!(
                "get {}: declared length over the {max} limit",
                key.as_str()
            )));
        }
        let capped = CappedByteStream {
            inner: response.bytes_stream(),
            seen: 0,
            max,
            key: key.as_str().to_string(),
            done: false,
        };
        Ok((declared, Box::pin(capped)))
    }

    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>> {
        let url = self
            .bucket
            .head_object(Some(&self.credentials), key.as_str())
            .sign(BLOB_GET_SIGN_TTL);
        let response = self
            .get_client
            .head(url)
            .send()
            .await
            .map_err(|e| UsecaseError::Blob(format!("head {}: {e}", key.as_str())))?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let response = response
            .error_for_status()
            .map_err(|e| UsecaseError::Blob(format!("head {}: {e}", key.as_str())))?;
        // HEAD без Content-Length — громкий отказ носителя, а не «нет
        // объекта»: confirm различает 404 и неизвестный размер.
        // Заголовок читаем напрямую: у HEAD reqwest content_length()
        // возвращает внутренний ноль hyper.
        let parsed = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        parsed.map(Some).ok_or_else(|| {
            UsecaseError::Blob(format!(
                "head {}: response carries no parseable Content-Length",
                key.as_str()
            ))
        })
    }

    async fn delete(&self, key: &BlobKey) -> UsecaseResult<()> {
        let url = self
            .bucket
            .delete_object(Some(&self.credentials), key.as_str())
            .sign(BLOB_GET_SIGN_TTL);
        let response = self
            .client
            .delete(url)
            .send()
            .await
            .map_err(|e| UsecaseError::Blob(format!("delete {}: {e}", key.as_str())))?;
        response
            .error_for_status()
            .map_err(|e| UsecaseError::Blob(format!("delete {}: {e}", key.as_str())))?;
        Ok(())
    }

    fn presign_get_url(&self, key: &BlobKey) -> String {
        self.bucket
            .get_object(Some(&self.credentials), key.as_str())
            .sign(Duration::from_secs(self.limits.presign_ttl_secs))
            .to_string()
    }

    fn presign_put_url(&self, key: &BlobKey, content_type: &str) -> String {
        let mut action = self
            .bucket
            .put_object(Some(&self.credentials), key.as_str());
        action.headers_mut().insert("content-type", content_type);
        action
            .sign(Duration::from_secs(self.limits.presign_put_ttl_secs))
            .to_string()
    }
}

/// Стенд (e2e/пробы): фиксирует key ↔ байты в памяти — полный туловой
/// контур без GitHub/S3 (образец — MemoryAssetStore #1171). Живёт только
/// в тестах: прод-бинарь мёртвый код не тащит.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryBlobStore {
    files: Mutex<Vec<(String, Vec<u8>, String)>>,
}

#[cfg(test)]
impl MemoryBlobStore {
    /// Снимок содержимого для ассертов тестов/стенда.
    pub fn contents(&self) -> Vec<(String, Vec<u8>, String)> {
        self.files.lock().expect("blobs lock").clone()
    }
}

/// Кап-обёртка транспорта (#2484): считает чанки на лету; превышение
/// капа — терминальный `BlobTooBig` вместо тела целиком. Ошибка
/// транспорта — терминальный `Blob` с ключом.
struct CappedByteStream<S> {
    inner: S,
    seen: usize,
    max: usize,
    key: String,
    done: bool,
}

impl<S> Stream for CappedByteStream<S>
where
    S: Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    type Item = UsecaseResult<bytes::Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        match Pin::new(&mut self.inner).poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if self.seen + chunk.len() > self.max {
                    self.done = true;
                    return Poll::Ready(Some(Err(UsecaseError::BlobTooBig(format!(
                        "get {}: object over the {} limit",
                        self.key, self.max
                    )))));
                }
                self.seen += chunk.len();
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(e))) => {
                self.done = true;
                Poll::Ready(Some(Err(UsecaseError::Blob(format!(
                    "get {}: {e}",
                    self.key
                )))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Потоковое чтение с потолком до буферизации: пресайн-заливка размером
/// не ограничена, поэтому объём проверяется по объявленной длине и по
/// каждому чанку — память не растёт до размера чужого объекта. Одна
/// копия: чанки сразу складываются в возвращаемый буфер.
async fn read_bounded(
    mut response: reqwest::Response,
    max: usize,
    key: &str,
) -> UsecaseResult<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|declared| declared as usize > max)
    {
        return Err(UsecaseError::BlobTooBig(format!(
            "get {key}: declared length over the {max} limit"
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| UsecaseError::Blob(format!("get {key}: {e}")))?
    {
        if bytes.len() + chunk.len() > max {
            return Err(UsecaseError::BlobTooBig(format!(
                "get {key}: object over the {max} limit"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "s3_get_tests.rs"]
mod s3_get_tests;

#[cfg(test)]
#[path = "s3_attachment_tests.rs"]
mod s3_attachment_tests;

#[cfg(test)]
#[async_trait]
impl BlobStore for MemoryBlobStore {
    async fn put(&self, key: &BlobKey, content_type: &str, bytes: &[u8]) -> UsecaseResult<()> {
        self.files.lock().expect("blobs lock").push((
            key.as_str().to_string(),
            bytes.to_vec(),
            content_type.to_string(),
        ));
        Ok(())
    }

    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>> {
        self.files
            .lock()
            .expect("blobs lock")
            .iter()
            .find(|(stored, _, _)| stored == key.as_str())
            .map(|(_, bytes, _)| bytes.clone())
            .ok_or_else(|| UsecaseError::Blob(format!("get {}: no such object", key.as_str())))
    }

    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>> {
        Ok(self
            .files
            .lock()
            .expect("blobs lock")
            .iter()
            .find(|(stored, _, _)| stored == key.as_str())
            .map(|(_, bytes, _)| bytes.len() as u64))
    }

    /// Чанки по 4 байта (#2484): стенд обязан доказывать сборку
    /// многочанкового стрима на отдаче и confirm-инкремент.
    async fn open_stream(
        &self,
        key: &BlobKey,
        max: usize,
    ) -> UsecaseResult<(Option<u64>, uwuwu_usecase::BlobStream)> {
        let bytes = self.get_bounded(key, max).await?;
        let declared = bytes.len() as u64;
        let chunks = bytes
            .chunks(4)
            .map(|c| Ok(bytes::Bytes::from(c.to_vec())))
            .collect();
        Ok((
            Some(declared),
            uwuwu_usecase::blobs::ChunksStream::chunk_stream(chunks),
        ))
    }

    async fn delete(&self, key: &BlobKey) -> UsecaseResult<()> {
        self.files
            .lock()
            .expect("blobs lock")
            .retain(|(stored, _, _)| stored != key.as_str());
        Ok(())
    }

    fn presign_get_url(&self, key: &BlobKey) -> String {
        format!("memory://{}", key.as_str())
    }

    fn presign_put_url(&self, key: &BlobKey, _content_type: &str) -> String {
        format!("memory-put://{}", key.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_store() -> TigrisBlobStore {
        TigrisBlobStore::new(TigrisConfig {
            endpoint: "https://t3.storageapi.dev".to_string(),
            region: "auto".to_string(),
            bucket: "uwuwu-blobs".to_string(),
            access_key: "tid_key".to_string(),
            secret: "tid_secret".to_string(),
            max_bytes: 20 * 1024 * 1024,
            presign_ttl_secs: 7 * 24 * 60 * 60,
            presign_put_ttl_secs: 5 * 60,
            put_sign_ttl_secs: 60,
            attachment_max_bytes: 100 * 1024 * 1024,
            attachment_gc_ttl_secs: 604_800,
        })
        .expect("конфиг валиден")
    }

    #[test]
    fn new_rejects_invalid_endpoint_loudly() {
        let err = TigrisBlobStore::new(TigrisConfig {
            endpoint: "not-a-url".to_string(),
            region: "auto".to_string(),
            bucket: "b".to_string(),
            access_key: "k".to_string(),
            secret: "s".to_string(),
            max_bytes: 20 * 1024 * 1024,
            presign_ttl_secs: 7 * 24 * 60 * 60,
            presign_put_ttl_secs: 5 * 60,
            put_sign_ttl_secs: 60,
            attachment_max_bytes: 100 * 1024 * 1024,
            attachment_gc_ttl_secs: 604_800,
        })
        .expect_err("громкий отказ конфига");
        assert!(err.contains("UWUWU_S3_ENDPOINT"), "{err}");
    }

    #[test]
    fn presign_get_url_carries_sigv4_query_and_bucket_host() {
        let store = fake_store();
        let key = BlobKey::parse("blobs/uwuwu/1292/a1b2c3d4-скрин.png").expect("ключ валиден");
        let url = store.presign_get_url(&key);
        assert!(
            url.starts_with("https://uwuwu-blobs.t3.storageapi.dev/"),
            "{url}"
        );
        assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"), "{url}");
        assert!(url.contains("X-Amz-Expires=604800"), "потолок SigV4: {url}");
        assert!(url.contains("X-Amz-SignedHeaders=host"), "{url}");
        assert!(url.contains("X-Amz-Signature="), "{url}");
        // Кириллица/пробелы — percent-encoded, путь не рвётся
        assert!(!url.contains(' '), "{url}");
    }

    #[test]
    fn presign_put_url_carries_short_ttl_and_signed_content_type() {
        let store = fake_store();
        let key = BlobKey::parse("blobs/uwuwu/1292/a1b2c3d4-скрин.png").expect("ключ валиден");
        let url = store.presign_put_url(&key, "image/png");
        assert!(url.contains("X-Amz-Expires=300"), "{url}");
        assert!(
            url.contains("X-Amz-SignedHeaders=content-type%3Bhost")
                || url.contains("X-Amz-SignedHeaders=content-type;host"),
            "тип в подписи: {url}"
        );
        assert!(url.contains("X-Amz-Signature="), "{url}");
        assert!(!url.contains(' '), "кириллица percent-encoded: {url}");
    }

    /// PUT-пресайн подписан ровно на один ключ и один Content-Type:
    /// смена любого из них меняет подпись, Path — тот же ключ, что в
    /// квитанции (правило «пресайн ↔ ключ» из Experience/mcp 24.11).
    #[test]
    fn presign_put_url_binds_signature_to_one_key_and_content_type() {
        let store = fake_store();
        let a = BlobKey::parse("blobs/uwuwu/1537/f0f0f0f0-one.png").expect("ключ a");
        let b = BlobKey::parse("blobs/uwuwu/1537/f0f0f0f1-two.png").expect("ключ b");

        let param = |u: &str, name: &str| {
            u.split('&')
                .find(|p| p.starts_with(&format!("{name}=")))
                .unwrap_or_default()
                .to_string()
        };
        let date = |u: &str| param(u, "X-Amz-Date");
        let sig = |u: &str| param(u, "X-Amz-Signature");
        let path = |u: &str| u.split('?').next().unwrap_or_default().to_string();

        // Подписи сравниваются только внутри одной секунды: иначе дата
        // сама по себе разведёт подписи и ассерт станет мёртвым (ревью
        // тестов #1537, Low-2). На границе секунды — переподпись.
        let mut urls = None;
        for _ in 0..20 {
            let ua = store.presign_put_url(&a, "image/png");
            let ub = store.presign_put_url(&b, "image/png");
            let uo = store.presign_put_url(&a, "application/octet-stream");
            if date(&ua) == date(&ub) && date(&ua) == date(&uo) {
                urls = Some((ua, ub, uo));
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let (url_a, url_b, url_a_other_ct) = urls.expect("подписи в одну секунду");

        assert_eq!(
            path(&url_a),
            "https://uwuwu-blobs.t3.storageapi.dev/blobs/uwuwu/1537/f0f0f0f0-one.png"
        );
        assert_eq!(
            path(&url_b),
            "https://uwuwu-blobs.t3.storageapi.dev/blobs/uwuwu/1537/f0f0f0f1-two.png"
        );
        assert_eq!(date(&url_a), date(&url_b), "сравнение в одной секунде");
        assert_eq!(
            date(&url_a),
            date(&url_a_other_ct),
            "сравнение в одной секунде"
        );
        assert_eq!(
            url_a.matches("X-Amz-Signature=").count(),
            1,
            "одна подпись в URL"
        );
        assert_ne!(sig(&url_a), sig(&url_b), "подпись привязана к ключу");
        assert_ne!(
            sig(&url_a),
            sig(&url_a_other_ct),
            "подпись привязана к Content-Type"
        );
    }

    #[tokio::test]
    async fn memory_store_roundtrips_key_bytes_and_content_type() {
        let store = MemoryBlobStore::default();
        let key = BlobKey::parse("blobs/uwuwu/misc/a1b2c3d4-x.png").expect("ключ валиден");
        store
            .put(&key, "image/png", b"\x89PNG")
            .await
            .expect("put ok");
        assert_eq!(
            store.presign_get_url(&key),
            "memory://blobs/uwuwu/misc/a1b2c3d4-x.png"
        );
        let contents = store.contents();
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0].0, "blobs/uwuwu/misc/a1b2c3d4-x.png");
        assert_eq!(contents[0].1, b"\x89PNG");
        assert_eq!(contents[0].2, "image/png");
    }

    /// Интеграционная граница (тестировщик #1292): TigrisBlobStore через
    /// реальный HTTP-транспорт (reqwest) против локального фейка S3.
    /// VirtualHost-стиль ведёт на `<bucket>.localhost` — RFC 6761 резолвит
    /// `*.localhost` в loopback; резолвера нет — стенд пропускается.
    #[tokio::test]
    async fn tigris_store_roundtrip_over_real_http_transport() {
        use std::net::ToSocketAddrs;
        if "uwuwu-blobs-it.localhost:1".to_socket_addrs().is_err() {
            eprintln!("*.localhost не резолвится — интеграционный стенд пропущен");
            return;
        }

        // Общий фейк (revью тестов #1537, Low-3): S3-маршрут `/<key>` с
        // проверкой подписи и агентские `/put/`,`/get/` — одна фикстура
        // на этот тест и на MCP-приёмку в tools_tests.rs.
        let fake = crate::api::test_support::BlobHttpFake::start().await;
        let port = fake.port;

        let store = TigrisBlobStore::new(TigrisConfig {
            endpoint: format!("http://localhost:{port}"),
            region: "auto".to_string(),
            bucket: "uwuwu-blobs-it".to_string(),
            access_key: "tid_it".to_string(),
            secret: "tid_it".to_string(),
            max_bytes: 20 * 1024 * 1024,
            presign_ttl_secs: 7 * 24 * 60 * 60,
            presign_put_ttl_secs: 5 * 60,
            put_sign_ttl_secs: 60,
            attachment_max_bytes: 100 * 1024 * 1024,
            attachment_gc_ttl_secs: 604_800,
        })
        .expect("конфиг валиден");
        let key = BlobKey::parse("blobs/uwuwu/1292/a1b2c3d4-скрин.png").expect("ключ валиден");

        store
            .put(&key, "image/png", b"\x89PNG-it")
            .await
            .expect("put через реальный HTTP-транспорт");
        {
            let (bytes, ctype) = fake
                .objects
                .lock()
                .expect("lock")
                .get(key.as_str())
                .cloned()
                .expect("фейк принял объект");
            assert_eq!(bytes.as_slice(), b"\x89PNG-it", "байты дошли до носителя");
            assert_eq!(ctype, "image/png", "content-type дошёл до носителя");
        }

        // Новый серверный путь чтения (#1915): тот же TigrisBlobStore и
        // настоящий reqwest-транспорт. Фейк S3 требует наличия query
        // `X-Amz-Signature`, но НЕ проверяет криптографию подписи — здесь
        // проверяется проводка и разбор ответа, не корректность SigV4.
        let read = store.get(&key).await.expect("get через SigV4-транспорт");
        assert_eq!(
            read.as_slice(),
            b"\x89PNG-it",
            "серверное чтение вернуло байты"
        );

        let url = store.presign_get_url(&key);
        let fetched = reqwest::get(&url)
            .await
            .expect("GET по presigned-ссылке")
            .error_for_status()
            .expect("presigned GET успешен");
        assert_eq!(
            fetched.bytes().await.expect("body").as_ref(),
            b"\x89PNG-it",
            "presigned GET возвращает записанные байты"
        );

        let anon = url.split('?').next().expect("path").to_string();
        let status = reqwest::get(&anon).await.expect("anon GET").status();
        assert_eq!(
            status,
            reqwest::StatusCode::FORBIDDEN,
            "GET без подписи — 403 (приватный бакет)"
        );

        let missing = BlobKey::parse("blobs/uwuwu/misc/ffffffff-none.png").expect("ключ валиден");
        let missing_url = store.presign_get_url(&missing);
        let resp = reqwest::get(&missing_url).await.expect("GET missing");
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::NOT_FOUND,
            "L-1: presign локален — URL на несуществующий ключ успешен, 404 на открытии"
        );

        let direct_key =
            BlobKey::parse("blobs/uwuwu/misc/f0f0f0f0-direct.png").expect("ключ валиден");
        let direct_url = store.presign_put_url(&direct_key, "image/png");
        reqwest::Client::new()
            .put(direct_url)
            .header("content-type", "image/png")
            .body("agent-bytes")
            .send()
            .await
            .expect("agent PUT by presigned URL")
            .error_for_status()
            .expect("PUT через presign успешен");
        let (bytes, ctype) = fake
            .objects
            .lock()
            .expect("lock")
            .get(direct_key.as_str())
            .cloned()
            .expect("объект от агента в фейке");
        assert_eq!(bytes.as_slice(), b"agent-bytes");
        assert_eq!(
            ctype, "image/png",
            "байты агента через presign дошли до носителя"
        );
    }
}

//! Юнит-матрица нативных вложений (#2374 С1): place/reserve/confirm
//! жизненный цикл, капы по путям, запрет перепривязки.

use super::{AttachmentMeta, AttachmentRepo, AttachmentState, AttachmentUseCase};
use crate::blobs::{test_blob_limits, BlobLimits, BlobStore};
use crate::error::{UsecaseError, UsecaseResult};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uwuwu_domain::{AttachmentId, BlobKey};

#[derive(Default)]
pub(crate) struct FakeStore {
    objects: Mutex<HashMap<String, Vec<u8>>>,
}

impl FakeStore {
    pub(crate) fn object_count(&self) -> usize {
        self.objects.lock().expect("lock").len()
    }
}

#[async_trait]
impl BlobStore for FakeStore {
    async fn put(&self, key: &BlobKey, _ct: &str, bytes: &[u8]) -> UsecaseResult<()> {
        self.objects
            .lock()
            .expect("lock")
            .insert(key.as_str().to_string(), bytes.to_vec());
        Ok(())
    }
    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>> {
        self.objects
            .lock()
            .expect("lock")
            .get(key.as_str())
            .cloned()
            .ok_or_else(|| UsecaseError::Blob("no such object".into()))
    }
    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>> {
        Ok(self
            .objects
            .lock()
            .expect("lock")
            .get(key.as_str())
            .map(|b| b.len() as u64))
    }
    async fn delete(&self, key: &BlobKey) -> UsecaseResult<()> {
        self.objects.lock().expect("lock").remove(key.as_str());
        Ok(())
    }
    /// Стрим чанками по 3 байта (#2484): confirm и отдача обязаны
    /// собирать байты и хэш инкрементно, а не одним куском.
    async fn open_stream(
        &self,
        key: &BlobKey,
        max: usize,
    ) -> UsecaseResult<(Option<u64>, crate::blobs::BlobStream)> {
        let bytes = self.get_bounded(key, max).await?;
        let declared = bytes.len() as u64;
        let chunks = bytes
            .chunks(3)
            .map(|c| Ok(bytes::Bytes::from(c.to_vec())))
            .collect();
        Ok((
            Some(declared),
            crate::blobs::ChunksStream::from_chunks(chunks),
        ))
    }
    fn presign_get_url(&self, key: &BlobKey) -> String {
        format!("presigned://{}", key.as_str())
    }
    fn presign_put_url(&self, key: &BlobKey, _ct: &str) -> String {
        format!("presigned-put://{}", key.as_str())
    }
}

#[derive(Default)]
pub(crate) struct FakeRepo {
    rows: Mutex<HashMap<String, AttachmentMeta>>,
}

#[async_trait]
impl AttachmentRepo for FakeRepo {
    async fn insert(&self, meta: &AttachmentMeta) -> UsecaseResult<()> {
        self.rows
            .lock()
            .expect("lock")
            .insert(meta.id.as_str().to_string(), meta.clone());
        Ok(())
    }
    async fn get(&self, id: &AttachmentId) -> UsecaseResult<Option<AttachmentMeta>> {
        Ok(self.rows.lock().expect("lock").get(id.as_str()).cloned())
    }
    async fn mark_ready(&self, id: &AttachmentId, size: u64, sha256: &str) -> UsecaseResult<()> {
        let mut rows = self.rows.lock().expect("lock");
        let row = rows
            .get_mut(id.as_str())
            .ok_or_else(|| UsecaseError::Blob("not found".into()))?;
        row.state = AttachmentState::Ready;
        row.size = Some(size);
        row.sha256 = Some(sha256.to_string());
        Ok(())
    }
    async fn link(
        &self,
        ids: &[AttachmentId],
        task: i64,
        comment: Option<i64>,
        project: &str,
    ) -> UsecaseResult<()> {
        let mut rows = self.rows.lock().expect("lock");
        for id in ids {
            let row = rows
                .get(id.as_str())
                .ok_or_else(|| UsecaseError::Blob("not found".into()))?;
            if row.project != project || !row.is_free() {
                return Err(UsecaseError::Blob("not linkable".into()));
            }
        }
        for id in ids {
            let row = rows.get_mut(id.as_str()).expect("checked above");
            row.task_number = Some(task);
            row.comment_id = comment;
        }
        Ok(())
    }
    async fn list_for_task(&self, task: i64) -> UsecaseResult<Vec<AttachmentMeta>> {
        Ok(self
            .rows
            .lock()
            .expect("lock")
            .values()
            .filter(|m| m.task_number == Some(task))
            .cloned()
            .collect())
    }
    async fn list_gc_candidates(
        &self,
        cutoff_ms: i64,
        limit: usize,
    ) -> UsecaseResult<Vec<AttachmentMeta>> {
        Ok(self
            .rows
            .lock()
            .expect("lock")
            .values()
            .filter(|m| m.is_gc_candidate(cutoff_ms))
            .take(limit)
            .cloned()
            .collect())
    }
    async fn claim_gc_candidate(
        &self,
        id: &AttachmentId,
        cutoff_ms: i64,
    ) -> UsecaseResult<Option<AttachmentMeta>> {
        let mut rows = self.rows.lock().expect("lock");
        match rows.get(id.as_str()) {
            Some(m) if m.is_gc_candidate(cutoff_ms) => Ok(rows.remove(id.as_str())),
            _ => Ok(None),
        }
    }
}

pub(crate) fn limits() -> BlobLimits {
    BlobLimits {
        attachment_max_bytes: 1024,
        ..test_blob_limits()
    }
}

/// Сборка стрима `open_ready` в тест-байты без futures-util.
pub(crate) async fn collect_ready(
    uc: &AttachmentUseCase,
    id: &AttachmentId,
) -> (AttachmentMeta, Vec<u8>) {
    let (meta, _declared, mut stream) = uc.open_ready(id).await.expect("open_ready");
    let mut bytes = Vec::new();
    while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        bytes.extend_from_slice(&chunk.expect("chunk"));
    }
    (meta, bytes)
}

pub(crate) fn case() -> (AttachmentUseCase, Arc<FakeStore>) {
    let store = Arc::new(FakeStore::default());
    let uc = AttachmentUseCase::ready(
        store.clone(),
        Arc::new(FakeRepo::default()),
        limits(),
        "https://example.test".into(),
    );
    (uc, store)
}

#[tokio::test]
async fn place_stores_bytes_ready_and_each_upload_is_new_object() {
    let (uc, _store) = case();
    let a = uc
        .place("shot.png", b"\x89PNG", "uwuwu", Some(7), "agent")
        .await
        .expect("place ok");
    let b = uc
        .place("shot.png", b"\x89PNG", "uwuwu", Some(7), "agent")
        .await
        .expect("place ok");
    assert_ne!(a.id, b.id, "без дедупа: новая загрузка — новый id");
    let (meta, bytes) = collect_ready(&uc, &a.id).await;
    assert_eq!(bytes, b"\x89PNG");
    assert_eq!(meta.state, AttachmentState::Ready);
    assert_eq!(meta.filename, "shot.png");
    assert!(meta.sha256.expect("sha").len() == 64);
    assert_eq!(
        uc.public_url(&a.id).expect("url"),
        format!("https://example.test/attachments/{}", a.id.as_str())
    );
}

#[tokio::test]
async fn place_over_cap_and_reserve_declared_over_cap_refuse_loudly() {
    let (uc, store) = case();
    let err = uc
        .place("big.bin", &vec![0u8; 1025], "uwuwu", None, "agent")
        .await
        .expect_err("over cap");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
    assert!(
        store.objects.lock().expect("lock").is_empty(),
        "объект не пишется"
    );
    let err = uc
        .reserve("big.bin", "uwuwu", None, Some(1025), "agent")
        .await
        .expect_err("declared over cap");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
}

#[tokio::test]
async fn reserve_confirm_lifecycle_pending_404_until_ready() {
    let (uc, store) = case();
    let r = uc
        .reserve("doc.pdf", "uwuwu", Some(7), Some(4), "agent")
        .await
        .expect("reserve ok");
    let err = uc.open_ready(&r.id).await;
    assert!(matches!(err, Err(UsecaseError::Blob(_))), "pending refused");
    let err = uc.confirm(&r.id).await.expect_err("no object yet");
    assert!(format!("{err}").contains("no uploaded object"), "{err}");
    // Агент заливает байты по presigned PUT напрямую в носитель.
    let meta = uc.meta(&r.id).await.expect("meta");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/pdf", b"%PDF")
        .await
        .expect("put");
    let done = uc.confirm(&r.id).await.expect("confirm ok");
    assert_eq!(done.state, AttachmentState::Ready);
    assert_eq!(done.size, Some(4));
    let (_, bytes) = collect_ready(&uc, &r.id).await;
    assert_eq!(bytes, b"%PDF");
}

#[tokio::test]
async fn place_at_exact_attachment_cap_passes_and_roundtrips() {
    // Граница капа (#2374): ровно `attachment_max_bytes` — проходит;
    // пин мутации `>` → `>=` в place-капе делает этот тест красным.
    let (uc, _store) = case();
    let receipt = uc
        .place("exact.bin", &vec![7u8; 1024], "uwuwu", None, "tester")
        .await
        .expect("exactly at cap passes");
    assert_eq!(receipt.size, 1024);
    let (_, bytes) = collect_ready(&uc, &receipt.id).await;
    assert_eq!(bytes.len(), 1024);
}

#[tokio::test]
async fn reserve_declared_and_confirmed_at_exact_cap_pass() {
    // Границы резерва и confirm: объявленные и фактические ровно
    // `attachment_max_bytes` проходят; мутации `>` → `>=` в reserve
    // (declared) и confirm (head size) краснят обе ветви по отдельности.
    let (uc, store) = case();
    let r = uc
        .reserve("exact.bin", "uwuwu", None, Some(1024), "tester")
        .await
        .expect("declared at cap passes reserve");
    let meta = uc.meta(&r.id).await.expect("meta");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/octet-stream", &vec![9u8; 1024])
        .await
        .expect("put at cap");
    let done = uc.confirm(&r.id).await.expect("confirm at cap passes");
    assert_eq!(done.state, AttachmentState::Ready);
    assert_eq!(done.size, Some(1024));
}

#[tokio::test]
async fn confirm_oversize_object_deletes_it_and_stays_pending() {
    let (uc, store) = case();
    let r = uc
        .reserve("big.bin", "uwuwu", None, None, "agent")
        .await
        .expect("reserve ok");
    let meta = uc.meta(&r.id).await.expect("meta");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/octet-stream", &vec![0u8; 2048])
        .await
        .expect("put oversize");
    let err = uc.confirm(&r.id).await.expect_err("oversize refused");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
    assert!(
        store.objects.lock().expect("lock").is_empty(),
        "oversize объект удалён"
    );
    let meta = uc.meta(&r.id).await.expect("meta");
    assert_eq!(
        meta.state,
        AttachmentState::Pending,
        "строка остаётся pending"
    );
}

#[tokio::test]
async fn confirm_hashes_streamed_chunks_incrementally() {
    // #2484: FakeStore отдаёт объект чанками по 3 байта — хэш и размер
    // confirm обязаны совпасть с полным объектом, а не с первым чанком.
    let (uc, store) = case();
    let r = uc
        .reserve("s.bin", "uwuwu", None, Some(7), "agent")
        .await
        .expect("reserve ok");
    let meta = uc.meta(&r.id).await.expect("meta");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/octet-stream", b"1234567")
        .await
        .expect("put");
    let done = uc.confirm(&r.id).await.expect("confirm ok");
    assert_eq!(done.size, Some(7));
    assert_eq!(
        done.sha256.as_deref(),
        Some(crate::blobs::sha256_hex(b"1234567").as_str())
    );
}

/// Стор с head в капе, но oversize именно потоком (#2484 ревью Common-1):
/// обе точки входа BlobTooBig в confirm (declared на open_stream и
/// терминальный чанк кап-обёртки) обязаны удалить объект и оставить
/// строку pending с единым текстом отказа.
struct StreamOversizeStore {
    inner: FakeStore,
    declared_refuse: bool,
}

#[async_trait]
impl BlobStore for StreamOversizeStore {
    async fn put(&self, key: &BlobKey, ct: &str, bytes: &[u8]) -> UsecaseResult<()> {
        self.inner.put(key, ct, bytes).await
    }
    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>> {
        self.inner.head(key).await
    }
    async fn delete(&self, key: &BlobKey) -> UsecaseResult<()> {
        self.inner.delete(key).await
    }
    async fn open_stream(
        &self,
        _key: &BlobKey,
        _max: usize,
    ) -> UsecaseResult<(Option<u64>, crate::blobs::BlobStream)> {
        if self.declared_refuse {
            return Err(UsecaseError::BlobTooBig(
                "declared length over the 1024 limit".into(),
            ));
        }
        Ok((
            Some(4),
            crate::blobs::ChunksStream::from_chunks(vec![
                Ok(bytes::Bytes::from(vec![1u8, 2])),
                Err(UsecaseError::BlobTooBig(
                    "object over the 1024 limit".into(),
                )),
            ]),
        ))
    }
    fn presign_get_url(&self, key: &BlobKey) -> String {
        self.inner.presign_get_url(key)
    }
    fn presign_put_url(&self, key: &BlobKey, ct: &str) -> String {
        self.inner.presign_put_url(key, ct)
    }
}

#[tokio::test]
async fn confirm_streamed_oversize_deletes_object_and_stays_pending() {
    for declared_refuse in [true, false] {
        let store = Arc::new(StreamOversizeStore {
            inner: FakeStore::default(),
            declared_refuse,
        });
        let uc = AttachmentUseCase::ready(
            store.clone(),
            Arc::new(FakeRepo::default()),
            limits(),
            "https://example.test".into(),
        );
        let r = uc
            .reserve("big.bin", "uwuwu", None, None, "agent")
            .await
            .expect("reserve ok");
        let meta = uc.meta(&r.id).await.expect("meta");
        let key = BlobKey::parse_read(&meta.blob_key).expect("key");
        // head видит 4 байта (в капе) — oversize приходит только потоком.
        store
            .put(&key, "application/octet-stream", b"1234")
            .await
            .expect("put");
        let err = uc
            .confirm(&r.id)
            .await
            .expect_err("streamed oversize refused");
        assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
        assert!(
            format!("{err}").contains("oversize object was deleted"),
            "единый текст отказа: {err}"
        );
        assert_eq!(
            store.inner.object_count(),
            0,
            "объект удалён потоковой веткой"
        );
        let meta = uc.meta(&r.id).await.expect("meta after");
        assert_eq!(
            meta.state,
            AttachmentState::Pending,
            "строка остаётся pending"
        );
    }
}

/// Пин тестировщика (#2484, фикс Low-2 ревью): мета врёт о размере
/// (999), живой объект по ключу — 5 байт. `open_ready` обязан отдать
/// declared живого стрима (5), именно из него роут строит
/// Content-Length; тело стрима — фактические 5 байт.
#[tokio::test]
async fn open_ready_declared_follows_live_object_not_meta() {
    let store = Arc::new(FakeStore::default());
    let repo = Arc::new(FakeRepo::default());
    let uc = AttachmentUseCase::ready(
        store.clone(),
        repo.clone(),
        limits(),
        "https://example.test".into(),
    );
    let id = AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a77").expect("uuid v4");
    let meta = AttachmentMeta {
        id: id.clone(),
        blob_key: format!("blobs/uwuwu/misc/{}-x.bin", id.as_str()),
        project: "uwuwu".into(),
        task_number: None,
        comment_id: None,
        filename: "x.bin".into(),
        content_type: "application/octet-stream".into(),
        size: Some(999),
        sha256: None,
        state: AttachmentState::Ready,
        created_by: "test".into(),
        created_ms: Some(1),
    };
    repo.insert(&meta).await.expect("insert");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/octet-stream", b"12345")
        .await
        .expect("put");
    let (opened_meta, declared, mut stream) = uc.open_ready(&id).await.expect("open_ready");
    assert_eq!(opened_meta.size, Some(999), "мета как в строке");
    assert_eq!(
        declared,
        Some(5),
        "declared следует за живым объектом, не метой"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        bytes.extend_from_slice(&chunk.expect("chunk"));
    }
    assert_eq!(bytes, b"12345");
}

/// Стор с падающим delete (#2484, пин тестировщика): захват строки
/// уже состоялся — сбой удаления объекта считается в failed.
struct FailingDeleteStore {
    inner: FakeStore,
}

#[async_trait]
impl BlobStore for FailingDeleteStore {
    async fn put(&self, key: &BlobKey, ct: &str, bytes: &[u8]) -> UsecaseResult<()> {
        self.inner.put(key, ct, bytes).await
    }
    async fn get(&self, key: &BlobKey) -> UsecaseResult<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn head(&self, key: &BlobKey) -> UsecaseResult<Option<u64>> {
        self.inner.head(key).await
    }
    async fn delete(&self, _key: &BlobKey) -> UsecaseResult<()> {
        Err(UsecaseError::Blob("simulated bucket delete failure".into()))
    }
    fn presign_get_url(&self, key: &BlobKey) -> String {
        self.inner.presign_get_url(key)
    }
    fn presign_put_url(&self, key: &BlobKey, ct: &str) -> String {
        self.inner.presign_put_url(key, ct)
    }
}

#[tokio::test]
async fn gc_delete_object_failure_counts_failed_and_row_is_gone() {
    let store = Arc::new(FailingDeleteStore {
        inner: FakeStore::default(),
    });
    let repo = Arc::new(FakeRepo::default());
    let limits = BlobLimits {
        attachment_gc_ttl_secs: 60,
        ..test_blob_limits()
    };
    let uc = AttachmentUseCase::ready(store.clone(), repo.clone(), limits, "https://x".into());
    let id = AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a78").expect("uuid");
    let meta = AttachmentMeta {
        id: id.clone(),
        blob_key: format!("blobs/uwuwu/misc/{}-x.bin", id.as_str()),
        project: "uwuwu".into(),
        task_number: None,
        comment_id: None,
        filename: "x.bin".into(),
        content_type: "application/octet-stream".into(),
        size: Some(4),
        sha256: None,
        state: AttachmentState::Ready,
        created_by: "test".into(),
        created_ms: Some(1),
    };
    repo.insert(&meta).await.expect("insert");
    let key = BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/octet-stream", b"data")
        .await
        .expect("put");
    let report = uc.gc_sweep(10_000_000_000).await.expect("sweep");
    assert_eq!((report.removed, report.bytes, report.failed), (1, 4, 1));
    assert!(uc.meta(&id).await.is_err(), "строка убрана");
    assert_eq!(store.inner.object_count(), 1, "объект-сирота остался");
    assert_eq!(
        uc.gc_sweep(10_000_000_000).await.expect("second").removed,
        0
    );
}

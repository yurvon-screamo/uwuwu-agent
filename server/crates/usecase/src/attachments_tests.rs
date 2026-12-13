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
}

pub(crate) fn limits() -> BlobLimits {
    BlobLimits {
        attachment_max_bytes: 1024,
        ..test_blob_limits()
    }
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
    let (meta, bytes) = uc.bytes(&a.id).await.expect("bytes ok");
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
    let err = uc.bytes(&r.id).await.expect_err("pending bytes refused");
    assert!(matches!(err, UsecaseError::Blob(_)), "{err}");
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
    let (_, bytes) = uc.bytes(&r.id).await.expect("bytes after confirm");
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
    let (_, bytes) = uc.bytes(&receipt.id).await.expect("bytes at cap");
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

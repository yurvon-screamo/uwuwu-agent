//! Пины GC вложений (#2484): старше/младше порога, висячие и
//! pending убраны (строка + объект, объём учтён), готовое связанное
//! не тронуто, URL убранного — обычный not-found метаданных.

use crate::attachments::attachments_tests::{FakeRepo, FakeStore};
use crate::blobs::BlobStore;
use crate::error::UsecaseResult;
use crate::{AttachmentRepo, AttachmentUseCase};
use std::sync::Arc;
use uwuwu_domain::{AttachmentId, BlobKey};

const NOW_MS: i64 = 10_000_000_000;
const OLD_MS: i64 = NOW_MS - 120_000;
const YOUNG_MS: i64 = NOW_MS - 1_000;

fn id(suffix: &str) -> AttachmentId {
    AttachmentId::parse(&format!("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a{suffix}")).expect("uuid v4")
}

fn meta(
    id: &AttachmentId,
    state: crate::AttachmentState,
    task: Option<i64>,
    created_ms: i64,
) -> crate::AttachmentMeta {
    crate::AttachmentMeta {
        id: id.clone(),
        blob_key: format!("blobs/uwuwu/misc/{}-x.bin", id.as_str()),
        project: "uwuwu".into(),
        task_number: task,
        comment_id: None,
        filename: "x.bin".into(),
        content_type: "application/octet-stream".into(),
        size: Some(4),
        sha256: None,
        state,
        created_by: "test".into(),
        created_ms: Some(created_ms),
    }
}

async fn seed(
    repo: &Arc<FakeRepo>,
    store: &Arc<FakeStore>,
    m: &crate::AttachmentMeta,
    object: Option<&[u8]>,
) -> UsecaseResult<()> {
    repo.insert(m).await?;
    if let Some(bytes) = object {
        let key = BlobKey::parse_read(&m.blob_key).expect("key");
        store.put(&key, "application/octet-stream", bytes).await?;
    }
    Ok(())
}

#[tokio::test]
async fn gc_sweep_removes_old_hanging_and_pending_keeps_linked_ready_and_young() {
    use crate::AttachmentState;
    let store = Arc::new(FakeStore::default());
    let repo = Arc::new(FakeRepo::default());
    let limits = crate::blobs::BlobLimits {
        attachment_gc_ttl_secs: 60,
        ..crate::blobs::test_blob_limits()
    };
    let uc = AttachmentUseCase::ready(store.clone(), repo.clone(), limits, "https://x".into());
    let hanging_ready = id("01");
    let hanging_pending = id("02");
    let pending_with_task = id("03");
    let linked_ready = id("04");
    let young_free = id("05");
    for (m, object) in [
        (
            meta(&hanging_ready, AttachmentState::Ready, None, OLD_MS),
            Some(&b"data"[..]),
        ),
        (
            meta(&hanging_pending, AttachmentState::Pending, None, OLD_MS),
            None,
        ),
        (
            meta(
                &pending_with_task,
                AttachmentState::Pending,
                Some(7),
                OLD_MS,
            ),
            Some(&b"data"[..]),
        ),
        (
            meta(&linked_ready, AttachmentState::Ready, Some(7), OLD_MS),
            Some(&b"data"[..]),
        ),
        (
            meta(&young_free, AttachmentState::Ready, None, YOUNG_MS),
            Some(&b"data"[..]),
        ),
    ] {
        seed(&repo, &store, &m, object).await.expect("seed");
    }

    let report = uc.gc_sweep(NOW_MS).await.expect("sweep");
    assert_eq!(
        report.removed, 3,
        "висячие ready+pending и pending-с-задачей"
    );
    assert_eq!(report.bytes, 8, "два реальных объекта по 4 байта");
    assert_eq!(report.failed, 0);
    for gone in [&hanging_ready, &hanging_pending, &pending_with_task] {
        assert!(
            uc.meta(gone).await.is_err(),
            "строка {} убрана",
            gone.as_str()
        );
    }
    assert_eq!(store.object_count(), 2, "объекты убранных удалены");
    for kept in [&linked_ready, &young_free] {
        assert!(uc.meta(kept).await.is_ok(), "строка {} жива", kept.as_str());
    }
}

#[tokio::test]
async fn gc_sweep_zero_ttl_is_noop() {
    use crate::AttachmentState;
    let store = Arc::new(FakeStore::default());
    let repo = Arc::new(FakeRepo::default());
    let limits = crate::blobs::BlobLimits {
        attachment_gc_ttl_secs: 0,
        ..crate::blobs::test_blob_limits()
    };
    let uc = AttachmentUseCase::ready(store.clone(), repo.clone(), limits, "https://x".into());
    let old = id("06");
    seed(
        &repo,
        &store,
        &meta(&old, AttachmentState::Pending, None, OLD_MS),
        None,
    )
    .await
    .expect("seed");
    let report = uc.gc_sweep(NOW_MS).await.expect("sweep");
    assert_eq!(report, crate::AttachmentGcReport::default());
    assert!(
        uc.meta(&old).await.is_ok(),
        "TTL=0 — kill-switch, строка жива"
    );
}

/// Пин тестировщика (#2484): ready, связанное только комментарием,
/// не кандидат; created ровно на cutoff — жив, cutoff-1 — убран;
/// повторный проход идемпотентен.
#[tokio::test]
async fn gc_keeps_comment_linked_and_exact_cutoff_second_sweep_noop() {
    use crate::AttachmentState;
    let store = Arc::new(FakeStore::default());
    let repo = Arc::new(FakeRepo::default());
    let limits = crate::blobs::BlobLimits {
        attachment_gc_ttl_secs: 60,
        ..crate::blobs::test_blob_limits()
    };
    let uc = AttachmentUseCase::ready(store.clone(), repo.clone(), limits, "https://x".into());
    let cutoff = NOW_MS - 60_000;
    let (at, over, linked) = (id("07"), id("08"), id("09"));
    let mut m = meta(&linked, AttachmentState::Ready, None, OLD_MS);
    m.comment_id = Some(42);
    for (mm, created) in [(&at, cutoff), (&over, cutoff - 1)] {
        seed(
            &repo,
            &store,
            &meta(mm, AttachmentState::Ready, None, created),
            Some(&b"data"[..]),
        )
        .await
        .expect("seed");
    }
    seed(&repo, &store, &m, Some(&b"data"[..]))
        .await
        .expect("seed");
    let report = uc.gc_sweep(NOW_MS).await.expect("sweep");
    assert_eq!((report.removed, report.failed), (1, 0));
    assert!(uc.meta(&at).await.is_ok(), "ровно на cutoff — не кандидат");
    assert!(uc.meta(&over).await.is_err(), "cutoff-1 — кандидат");
    assert!(
        uc.meta(&linked).await.is_ok(),
        "связанное комментарием живо"
    );
    assert_eq!(
        uc.gc_sweep(NOW_MS).await.expect("second"),
        crate::AttachmentGcReport::default()
    );
}

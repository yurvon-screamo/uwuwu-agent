#![allow(dead_code)]
//! PG-контракт репозитория вложений (#2374): insert/get/mark_ready/link
//! поверх живого PostgreSQL (docker pgvector через ops/pg-test.sh).
//! Пин uuid-параметров: id уходит в колонку uuid — строковый параметр
//! без каста ломает запрос (живой стенд 13.12.2026).

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::pg_board;
use uwuwu_domain::AttachmentId;
use uwuwu_usecase::{AttachmentMeta, AttachmentRepo, AttachmentState, TaskBoardRepo};

fn meta(id: &str, task: Option<i64>) -> AttachmentMeta {
    AttachmentMeta {
        id: AttachmentId::parse(id).expect("uuid v4"),
        blob_key: format!("blobs/uwuwu/misc/{id}-shot.png"),
        project: "uwuwu".to_string(),
        task_number: task,
        comment_id: None,
        filename: "shot.png".to_string(),
        content_type: "image/png".to_string(),
        size: Some(11),
        sha256: Some("ab".repeat(32)),
        state: AttachmentState::Ready,
        created_by: "test".to_string(),
        created_ms: None,
    }
}

#[tokio::test]
async fn attachments_repo_roundtrip_and_link_rules() {
    let Some((board, _pool, _dbname, _admin)) = pg_board("attachments").await else {
        return;
    };
    let task = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Вложения PG-контракт",
            "## Постановка\n\nТело.",
            Some("Feature"),
        )
        .await
        .expect("create task");
    let posted = board
        .post_comment_as(task, "комментарий с вложением", "owner", None)
        .await
        .expect("post comment");
    let comment_id = posted.database_id.expect("comment id") as i64;

    // insert с uuid-кастом + get + list_for_task (свободное id — пусто)
    let free = meta("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b", None);
    board.insert(&free).await.expect("insert uuid cast");
    let got = board.get(&free.id).await.expect("get").expect("row exists");
    assert_eq!(got.filename, "shot.png");
    assert_eq!(got.state, AttachmentState::Ready);
    assert!(got.is_free());
    assert!(board
        .list_for_task(task as i64)
        .await
        .expect("list")
        .is_empty());

    // pending -> mark_ready
    let mut pending = meta("9c8b7a6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d", None);
    pending.state = AttachmentState::Pending;
    pending.size = None;
    pending.sha256 = None;
    board.insert(&pending).await.expect("insert pending");
    board
        .mark_ready(&pending.id, 42, &"cd".repeat(32))
        .await
        .expect("mark_ready");
    let got = board.get(&pending.id).await.expect("get").expect("row");
    assert_eq!(got.state, AttachmentState::Ready);
    assert_eq!(got.size, Some(42));

    // link к задаче+комментарию; повторная привязка — громкий отказ
    board
        .link(
            std::slice::from_ref(&free.id),
            task as i64,
            Some(comment_id),
            "uwuwu",
        )
        .await
        .expect("link free");
    let list = board.list_for_task(task as i64).await.expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].comment_id, Some(comment_id));
    let err = board
        .link(std::slice::from_ref(&free.id), task as i64, None, "uwuwu")
        .await
        .expect_err("relink refused");
    assert!(format!("{err}").contains("already linked"), "{err}");
    // чужой проект — отказ
    let err = board
        .link(
            std::slice::from_ref(&pending.id),
            task as i64,
            None,
            "other",
        )
        .await
        .expect_err("foreign project refused");
    assert!(format!("{err}").contains("belongs to project"), "{err}");
}

/// GC-кандидаты поверх живого PG (#2484): листинг по предикату
/// (старое висячее/pending), охраняемый захват удаляет только
/// кандидата; связанное ready и свежее — вне списка и под гардом.
#[tokio::test]
async fn attachments_gc_candidates_and_guarded_claim() {
    let Some((board, pool, _dbname, _admin)) = pg_board("attachments_gc").await else {
        return;
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64;
    let cutoff_ms = now_ms - 86_400_000;
    // task_number — FK в tasks: связанные строки только с живой задачей.
    let task = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Вложения GC-контракт",
            "## Постановка\n\nТело.",
            Some("Feature"),
        )
        .await
        .expect("create task");
    let task_id = task as i64;
    let old_free = meta("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1", None);
    let mut old_pending = meta("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2", Some(task_id));
    old_pending.state = AttachmentState::Pending;
    let linked_ready = meta("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3", Some(task_id));
    let young_free = meta("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa4", None);
    for m in [&old_free, &old_pending, &linked_ready, &young_free] {
        board.insert(m).await.expect("insert");
    }
    let client = pool.get().await.expect("client");
    client
        .execute(
            "UPDATE attachments SET created_at = now() - interval '2 days' \
             WHERE id IN ($1::text::uuid, $2::text::uuid, $3::text::uuid)",
            &[
                &old_free.id.as_str().to_string(),
                &old_pending.id.as_str().to_string(),
                &linked_ready.id.as_str().to_string(),
            ],
        )
        .await
        .expect("backdate");

    let candidates = board
        .list_gc_candidates(cutoff_ms, 100)
        .await
        .expect("list candidates");
    let ids: Vec<String> = candidates
        .iter()
        .map(|m| m.id.as_str().to_string())
        .collect();
    assert!(
        ids.contains(&old_free.id.as_str().to_string()),
        "висячее ready: {ids:?}"
    );
    assert!(
        ids.contains(&old_pending.id.as_str().to_string()),
        "pending с задачей-маркером: {ids:?}"
    );
    assert!(
        !ids.contains(&linked_ready.id.as_str().to_string()),
        "связанное мимо: {ids:?}"
    );
    assert!(
        !ids.contains(&young_free.id.as_str().to_string()),
        "свежее мимо: {ids:?}"
    );

    let claimed = board
        .claim_gc_candidate(&old_free.id, cutoff_ms)
        .await
        .expect("claim");
    assert!(claimed.is_some(), "кандидат захвачен");
    assert!(
        board.get(&old_free.id).await.expect("get").is_none(),
        "строка удалена"
    );
    let refused = board
        .claim_gc_candidate(&linked_ready.id, cutoff_ms)
        .await
        .expect("guarded claim");
    assert!(refused.is_none(), "гард не даёт тронуть связанное");
    assert!(
        board.get(&linked_ready.id).await.expect("get").is_some(),
        "связанное живо"
    );
}

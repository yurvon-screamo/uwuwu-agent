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

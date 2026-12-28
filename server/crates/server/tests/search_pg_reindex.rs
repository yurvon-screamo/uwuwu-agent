//! Пины записи PG-индекса поиска (uwuwu#3297): батч-переписывание чанков
//! документа и кэш дайджестов задач. Крейт бинарный, lib-таргета нет:
//! модули search и db зеркалятся по #[path] (паттерн semantic_contract).

#![allow(dead_code)]

mod search;

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use search::issue_fake::{task, CountingIssues};
use search::support::{docs_of, open_backend, pg_test};
use std::sync::{Arc, Mutex};
use uwuwu_usecase::SemanticBackend;

#[tokio::test]
async fn doc_edit_rewrites_changed_chunks_and_truncates_tail() {
    let Some(pg) = pg_test("batch-reindex").await else {
        return;
    };
    let slug = "Projects/x/Батч";
    let p1 = "первый абзац про хранение. ".repeat(90);
    let p2 = "второй абзац про поиск. ".repeat(90);
    let p3 = "третий абзац про деплой. ".repeat(90);
    let p4 = "четвёртый абзац про ревизии. ".repeat(90);
    let v1 = docs_of(&[(slug, &format!("# Батч\n\n{p1}\n\n{p2}\n\n{p3}\n\n{p4}"))]);
    // Каждая правка длинная (repeat), чтобы стать отдельным чанком, а не
    // упаковкой двух коротких абзацев в один буфер chunk_text.
    let p2_new = "правка второго абзаца про поиск. ".repeat(90);
    let p3_new = "правка третьего абзаца про журналы. ".repeat(90);
    let v2 = docs_of(&[(slug, &format!("# Батч\n\n{p1}\n\n{p2_new}\n\n{p3_new}"))]);
    let backend = open_backend(&pg, v1, None).await;
    assert_eq!(backend.sync_index(10).await.expect("v1"), 1);
    let client = pg.pool.get().await.expect("client");
    async fn rows(client: &deadpool_postgres::Client, slug: &str) -> Vec<(i32, String)> {
        client
            .query(
                "SELECT idx, ctid::text FROM search_chunks WHERE slug = $1 ORDER BY idx",
                &[&slug],
            )
            .await
            .expect("chunks")
            .iter()
            .map(|r| (r.get::<_, i32>(0), r.get::<_, String>(1)))
            .collect()
    }
    let before = rows(&client, slug).await;
    assert_eq!(before.len(), 5, "заголовок + четыре абзаца: {before:?}");

    let backend = open_backend(&pg, v2, None).await;
    assert_eq!(backend.sync_index(10).await.expect("v2"), 1);
    let after = rows(&client, slug).await;
    assert_eq!(
        after.len(),
        4,
        "хвост за концом нового набора удалён: {after:?}"
    );
    assert!(
        after.iter().map(|(idx, _)| *idx).eq(0..4),
        "позиции непрерывны: {after:?}"
    );
    assert_eq!(
        after[0].1, before[0].1,
        "неизменный заголовок на месте: {after:?}"
    );
    assert_eq!(
        after[1].1, before[1].1,
        "неизменный первый абзац на месте: {after:?}"
    );
    assert_ne!(
        after[2].1, before[2].1,
        "изменившийся чанк переписан: {after:?}"
    );
    assert_ne!(
        after[3].1, before[3].1,
        "второй изменившийся чанк переписан: {after:?}"
    );
    let text: String = client
        .query_one(
            "SELECT text FROM search_chunks WHERE slug = $1 AND idx = 2",
            &[&slug],
        )
        .await
        .expect("text")
        .get(0);
    assert!(
        text.starts_with("правка второго"),
        "новый текст второго абзаца на позиции 2: {text:?}"
    );
    let hits = backend
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("fulltext");
    assert!(hits.is_empty(), "удалённые абзацы не находятся: {hits:?}");
    pg.cleanup().await;
}

#[tokio::test]
async fn issue_digest_cache_reads_only_changed_bodies() {
    let Some(pg) = pg_test("issue-cache").await else {
        return;
    };
    let issues = Arc::new(CountingIssues {
        stamps: Mutex::new(Vec::new()),
        bodies: Mutex::new(std::collections::HashMap::new()),
        body_calls: Mutex::new(Vec::new()),
    });
    issues.set_body(task(501, "текст первой задачи про зефиркрипт"));
    issues.set_body(task(502, "текст второй задачи про абрикосовыймаркер"));
    issues.set_stamp(501, 1_000);
    issues.set_stamp(502, 1_000);
    let backend = open_backend(&pg, std::collections::HashMap::new(), Some(issues.clone())).await;

    assert_eq!(
        backend.sync_index(10).await.expect("тик 1"),
        2,
        "оба дайджеста"
    );
    assert_eq!(
        issues.calls(),
        vec![vec![501, 502]],
        "первый тик читает оба тела"
    );

    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(
        backend.sync_index(10).await.expect("тик 2"),
        0,
        "без изменений"
    );
    assert!(
        issues.calls().iter().all(|numbers| numbers.is_empty()),
        "тик без изменений не запрашивает тела: {:?}",
        issues.calls()
    );

    issues.set_body(task(501, "текст первой задачи после правки"));
    issues.set_stamp(501, 2_000);
    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(
        backend.sync_index(10).await.expect("тик 3"),
        1,
        "правка одной задачи"
    );
    assert_eq!(
        issues.calls(),
        vec![vec![501]],
        "читает ровно изменившуюся задачу"
    );
    let hits = backend
        .fulltext(&["правки".to_string()], 5)
        .await
        .expect("fulltext");
    assert_eq!(
        hits,
        vec!["task-501".to_string()],
        "новый текст в индексе: {hits:?}"
    );

    // Задача выпала из окна recent_issue_stamps: её запись уходит из кэша.
    issues.set_body(task(502, "текст второй задачи после возврата"));
    issues.set_stamp(502, 3_000);
    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(backend.sync_index(10).await.expect("тик 4"), 1);
    assert_eq!(issues.calls(), vec![vec![502]]);
    pg.cleanup().await;
}

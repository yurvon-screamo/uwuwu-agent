//! Контракт индексации комментариев задач (uwuwu#2367): слаг
//! task-<номер>-c<id>, находка fulltext, идемпотентность второго
//! синка, бюджет дробит корпус, prune щадит комментарии.

#[allow(dead_code)]
mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
mod search;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use deadpool_postgres::Pool;
use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder};
use uwuwu_usecase::{
    IssueCommentDigest, IssueDigest, IssueIndexSource, SemanticBackend, TaskBoardRepo,
    UsecaseResult, WikiRepo,
};

/// Фейковый источник: pending — комментарии без слага в search_meta
/// (та же семантика, что PG-запрос источника), новейшие первыми.
struct FakeComments {
    pool: Pool,
    comments: Vec<IssueCommentDigest>,
}

fn digest(comment_id: i64, body: &str) -> IssueCommentDigest {
    IssueCommentDigest {
        comment_id,
        number: 777,
        actor_kind: "owner".to_string(),
        actor_ref: None,
        created_day: "2026-12-12".to_string(),
        body: body.to_string(),
    }
}

#[async_trait]
impl IssueIndexSource for FakeComments {
    async fn recent_issues(&self, _limit: usize) -> UsecaseResult<Vec<IssueDigest>> {
        Ok(Vec::new())
    }

    async fn pending_issue_comments(&self, limit: usize) -> UsecaseResult<Vec<IssueCommentDigest>> {
        let client = self.pool.get().await.expect("client");
        let rows = client
            .query("SELECT slug FROM search_meta", &[])
            .await
            .expect("slugs");
        let known: std::collections::HashSet<String> =
            rows.iter().map(|r| r.get::<_, String>(0)).collect();
        let mut pending: Vec<IssueCommentDigest> = self
            .comments
            .iter()
            .filter(|c| !known.contains(&format!("task-{}-c{}", c.number, c.comment_id)))
            .cloned()
            .collect();
        pending.sort_by_key(|c| std::cmp::Reverse(c.comment_id));
        pending.truncate(limit);
        Ok(pending)
    }
}

#[tokio::test]
async fn comments_indexed_findable_and_idempotent() {
    let Some(pg) = pg_test("comments-basic").await else {
        return;
    };
    let comments = vec![
        digest(11, "Решение владельца: зефиркрипт принят в работу."),
        digest(12, "Второй комментарий про другой предмет."),
    ];
    let b = open_backend(pg.pool.clone(), comments).await;
    assert_eq!(b.sync_index(10).await.expect("тик 1"), 2);
    let hits = b
        .fulltext(&["зефиркрипт".to_string()], 5)
        .await
        .expect("fulltext");
    assert_eq!(
        hits,
        vec!["task-777-c11".to_string()],
        "находится сам комментарий"
    );
    // Semantic-секция тем же слагом (Low ревью кода): чанки комментария
    // идут общим reindex, но регресс именно в semantic-выдаче комментариев
    // обязан ловиться здесь, а не только на вики-слагах.
    let semantic = b
        .search("зефиркрипт принят в работу", 5)
        .await
        .expect("semantic search");
    assert!(
        semantic.iter().any(|(_, slug)| slug == "task-777-c11"),
        "semantic находит слаг комментария: {semantic:?}"
    );
    let client = pg.pool.get().await.expect("client");
    let text: String = client
        .query_one(
            "SELECT text FROM search_chunks WHERE slug = 'task-777-c11' ORDER BY idx LIMIT 1",
            &[],
        )
        .await
        .expect("chunk")
        .get(0);
    assert!(
        text.starts_with("#777 · комментарий 11 · owner · 2026-12-12\n\n"),
        "шапка в первом чанке: {text:?}"
    );
    assert_eq!(b.sync_index(10).await.expect("тик 2"), 0, "идемпотентность");
    // Пин поля comments события semantic.index_state (Low ревью кода):
    // SQL-регулярка подсчёта обязана совпадать с ручным предикатом
    // слага по всем слагим search_meta — иначе пост-деплойная проба
    // добора корпуса ослепнет молча (ошибка подсчёта глотается в None).
    let sql_comments: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug ~ '^task-[0-9]+-c[0-9]+$'",
            &[],
        )
        .await
        .expect("sql comments count")
        .get(0);
    let rows = client
        .query("SELECT slug FROM search_meta", &[])
        .await
        .expect("all slugs");
    let manual = rows
        .iter()
        .filter(|r| {
            let slug: String = r.get(0);
            let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
            slug.strip_prefix("task-")
                .is_some_and(|rest| match rest.split_once("-c") {
                    None => false,
                    Some((num, cid)) => digits(num) && digits(cid),
                })
        })
        .count() as i64;
    assert_eq!(
        sql_comments, 2,
        "поле comments после индексации двух комментариев"
    );
    assert_eq!(
        sql_comments, manual,
        "SQL-регулярка == ручной предикат слага"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn budget_splits_comment_corpus_newest_first() {
    let Some(pg) = pg_test("comments-budget").await else {
        return;
    };
    let comments = vec![
        digest(21, "старый зефиркрипт"),
        digest(22, "средний комментарий"),
        digest(23, "свежий зефиркрипт"),
    ];
    let b = open_backend(pg.pool.clone(), comments).await;
    assert_eq!(b.sync_index(2).await.expect("тик 1"), 2);
    let hits = b
        .fulltext(&["зефиркрипт".to_string()], 5)
        .await
        .expect("fulltext после тика 1");
    assert_eq!(
        hits,
        vec!["task-777-c23".to_string()],
        "свежий дотянулся первым тиком, старый ещё ждёт: {hits:?}"
    );
    assert_eq!(b.sync_index(2).await.expect("тик 2"), 1);
    assert_eq!(b.sync_index(2).await.expect("тик 3"), 0);
    pg.cleanup().await;
}

#[tokio::test]
async fn prune_spares_comment_slugs_but_not_malformed() {
    let Some(pg) = pg_test("comments-prune").await else {
        return;
    };
    let b = open_backend(pg.pool.clone(), vec![digest(31, "комментарий")]).await;
    assert_eq!(b.sync_index(10).await.expect("seed"), 1);
    // Битый слаг рядом — прежний prune его сносит, комментарий щадит.
    let client = pg.pool.get().await.expect("client");
    client
        .execute(
            "INSERT INTO search_meta (slug, doc_hash) VALUES ('task-777-x31', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')",
            &[],
        )
        .await
        .expect("malformed meta");
    assert_eq!(b.sync_index(10).await.expect("prune tick"), 1);
    let kept: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777-c31'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(kept, 1, "слаг комментария пережил prune при пустой вики");
    let gone: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777-x31'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(gone, 0, "битая форма вычищена");
    pg.cleanup().await;
}

#[tokio::test]
async fn long_comment_tail_is_indexed_without_truncation() {
    let Some(pg) = pg_test("comments-long").await else {
        return;
    };
    // Тело длиннее чанка и обрезки дайджеста: уникальный маркер —
    // в последнем абзаце. Хвост обязан находиться (план #2367:
    // обрезки digest_chars у комментариев нет).
    let filler = "Заполнительная строка про обычные вещи и служебные детали \
                  внутри длинного вердикта по обычному поводу. "
        .repeat(3);
    let mut paragraphs: Vec<String> = (0..8).map(|_| filler.clone()).collect();
    paragraphs.push("Финальный абзац вердикта: хвостзефир стоит в самом конце.".to_string());
    let body = paragraphs.join("\n\n");
    let b = open_backend(pg.pool.clone(), vec![digest(41, &body)]).await;
    assert_eq!(b.sync_index(10).await.expect("тик"), 1);
    let client = pg.pool.get().await.expect("client");
    let chunks: i64 = client
        .query_one(
            "SELECT count(*) FROM search_chunks WHERE slug = 'task-777-c41'",
            &[],
        )
        .await
        .expect("chunks")
        .get(0);
    assert!(chunks >= 2, "длинное тело разбито на чанки: {chunks}");
    let hits = b
        .fulltext(&["хвостзефир".to_string()], 5)
        .await
        .expect("fulltext хвоста");
    assert_eq!(
        hits,
        vec!["task-777-c41".to_string()],
        "хвост находится поиском"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn budget_spent_on_prune_defers_comments_to_next_tick() {
    let Some(pg) = pg_test("comments-prune-budget").await else {
        return;
    };
    let b = open_backend(
        pg.pool.clone(),
        vec![digest(51, "Комментарий про абрикосовыймаркер второй раз.")],
    )
    .await;
    // Чужие слаги в индексе: prune не ограничен бюджетом и за тик
    // сносит оба — changed (2) превышает бюджет тика (1), остаток
    // для комментариев обязан считаться saturating-вычитанием.
    let client = pg.pool.get().await.expect("client");
    for slug in ["wiki/stale-doc", "wiki/stale-doc-2"] {
        client
            .execute(
                "INSERT INTO search_meta (slug, doc_hash) VALUES ($1, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')",
                &[&slug],
            )
            .await
            .expect("stale meta");
    }
    assert_eq!(
        b.sync_index(1).await.expect("тик 1"),
        2,
        "prune вынес changed сверх бюджета тика"
    );
    let hits = b
        .fulltext(&["абрикосовыймаркер".to_string()], 5)
        .await
        .expect("fulltext после тика 1");
    assert!(
        hits.is_empty(),
        "комментарий ждёт следующего тика: {hits:?}"
    );
    assert_eq!(
        b.sync_index(1).await.expect("тик 2"),
        1,
        "комментарий дотянут"
    );
    let hits = b
        .fulltext(&["абрикосовыймаркер".to_string()], 5)
        .await
        .expect("fulltext после тика 2");
    assert_eq!(hits, vec!["task-777-c51".to_string()]);
    pg.cleanup().await;
}

#[tokio::test]
async fn real_board_comment_reaches_search_and_leaves_pending() {
    let Some((board, pool, dbname, admin)) = board::pg_board("comments-join").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Задача для стыка поиска",
            "Тело задачи для стыка.",
            Some("Feature"),
        )
        .await
        .expect("create");
    let posted = board
        .post_comment(n, "Решение стыка: грушевыймаркер принят.")
        .await
        .expect("post comment");
    let cid = posted.database_id.expect("comment id") as i64;
    let source: Arc<dyn IssueIndexSource> = Arc::new(board);
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::new(),
    });
    let b = PgSemanticBackend::open(
        pool.clone(),
        wiki,
        Some(source.clone()),
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("open");
    assert_eq!(
        b.sync_index(10).await.expect("тик"),
        2,
        "тело задачи и комментарий"
    );
    let slug = format!("task-{n}-c{cid}");
    let hits = b
        .fulltext(&["грушевыймаркер".to_string()], 5)
        .await
        .expect("fulltext стыка");
    assert_eq!(
        hits,
        vec![slug.clone()],
        "настоящий комментарий найден слагом"
    );
    let pending = source.pending_issue_comments(10).await.expect("pending");
    assert!(
        pending.iter().all(|c| c.comment_id != cid),
        "после синка комментарий не висит в pending: {pending:?}"
    );
    drop(b);
    drop(source);
    board::cleanup(pool, dbname, admin).await;
}

async fn open_backend(pool: Pool, comments: Vec<IssueCommentDigest>) -> PgSemanticBackend {
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::new(),
    });
    let source: Arc<dyn IssueIndexSource> = Arc::new(FakeComments {
        pool: pool.clone(),
        comments,
    });
    PgSemanticBackend::open(pool, wiki, Some(source), Arc::new(FixedEmbedder))
        .await
        .expect("open")
}

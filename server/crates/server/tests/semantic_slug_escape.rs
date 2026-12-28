//! Интеграционный пин #1392/#2216: слаг вики-дока с апострофом и % не
//! рвёт SQL — все запросы PG-бэкенда параметризованы. Semantic sync
//! индексирует такой док, док находится поиском, повторный sync — no-op.
//!
//! Крейт бинарный, lib-таргета нет: модули search подключаются
//! зеркалом tests/search/mod.rs (паттерн mock_route_coverage);
//! слой db — зеркалом на корне крейта.

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
mod search;

use std::collections::HashMap;
use std::sync::Arc;

use search::pg_backend::PgSemanticBackend;
use search::semantic::Embedder;
use search::support::{pg_test, FakeWiki, FixedEmbedder, PgTest};
use uwuwu_usecase::SemanticBackend;

/// Слаг с апострофом и процентом: апостроф рвёт литерал, % — паттерн LIKE.
const QUOTED_SLUG: &str = "Experience/platform/Фабрика uwuwu: хвосты amend'а 100% \"merge\"";
const DOC_MD: &str =
    "# Пин #1392\n\nТекст дока с amend'а и 100% — чанки перезаливаются после delete.";

/// Гейт-фикстура: PG-бэкенд с доком-кавычкой на изолированной БД.
async fn backend_with_quoted_doc() -> Option<(PgSemanticBackend, PgTest)> {
    let pg = pg_test("1392").await?;
    let wiki = Arc::new(FakeWiki {
        docs: HashMap::from([(
            QUOTED_SLUG.to_string(),
            (DOC_MD.to_string(), "sha-1392".to_string()),
        )]),
    });
    let embeddings: Arc<dyn Embedder> = Arc::new(FixedEmbedder);
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, embeddings)
        .await
        .expect("open pg backend");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[QUOTED_SLUG]).await;
    Some((backend, pg))
}

#[tokio::test]
async fn sync_indexes_doc_with_quotes_in_slug() {
    let Some((backend, pg)) = backend_with_quoted_doc().await else {
        return;
    };
    let indexed = backend.sync_index(10).await.expect("sync ok");
    assert_eq!(indexed, 1);
    pg.cleanup().await;
}

#[tokio::test]
async fn synced_doc_with_quotes_in_slug_is_found_by_search() {
    let Some((backend, pg)) = backend_with_quoted_doc().await else {
        return;
    };
    backend.sync_index(10).await.expect("sync ok");

    // Текст запроса произволен: стаб отдаёт константный нулевой вектор,
    // матчинг идёт по векторам, не по лексике (замечание ревью #1392).
    let hits = backend.search("аменд", 5).await.expect("search ok");

    assert!(
        hits.iter().any(|(_, slug)| slug == QUOTED_SLUG),
        "hits: {hits:?}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn resync_of_unchanged_corpus_indexes_nothing() {
    let Some((backend, pg)) = backend_with_quoted_doc().await else {
        return;
    };
    backend.sync_index(10).await.expect("first sync ok");

    let indexed = backend.sync_index(10).await.expect("resync ok");

    assert_eq!(indexed, 0);
    pg.cleanup().await;
}

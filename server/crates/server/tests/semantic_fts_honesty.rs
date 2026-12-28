//! Интеграционный пин #1473/#2216: отказ полнотекста не молчит —
//! fulltext() пробрасывает Err в usecase; simple-токенизатор tsvector
//! покрывает латиницу и кириллицу; корпус, проиндексированный до
//! «перезапуска», находится без реиндексации, дельта доезжает новым тиком.
//!
//! Крейт бинарный, lib-таргета нет: модули search подключаются
//! зеркалом tests/search/mod.rs (паттерн semantic_slug_escape).

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
mod search;

use std::collections::HashMap;
use std::sync::Arc;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder, PgTest};
use uwuwu_usecase::SemanticBackend;

const SLUG_A: &str = "Experience/platform/Пин полнотекста: база";
const SLUG_B: &str = "Experience/platform/Пин полнотекста: объём";
const SLUG_C: &str = "Experience/platform/Пин полнотекста: дельта";
const SLUG: &str = "Experience/platform/Пин честного полнотекста";
const DOC_MD: &str = "# Пин #1473\n\nRailway деплой монолита идёт мержем в master.";

async fn seeded_backend() -> Option<(PgSemanticBackend, PgTest)> {
    let pg = pg_test("fts-honesty").await?;
    let wiki = Arc::new(FakeWiki {
        docs: HashMap::from([(
            SLUG.to_string(),
            (DOC_MD.to_string(), "sha-1473".to_string()),
        )]),
    });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open pg backend");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[SLUG]).await;
    backend.sync_index(10).await.expect("seed sync ok");
    Some((backend, pg))
}

#[tokio::test]
async fn fts_finds_seeded_doc_latin_and_cyrillic() {
    let Some((backend, pg)) = seeded_backend().await else {
        return;
    };
    let latin = backend.fulltext(&["railway".to_string()], 5).await;
    assert!(
        latin.as_ref().expect("fts ok").iter().any(|s| s == SLUG),
        "сеяный док находится FTS (латиница), факт: {latin:?}"
    );
    let cyrillic = backend.fulltext(&["монолита".to_string()], 5).await;
    assert!(
        cyrillic.as_ref().expect("fts ok").iter().any(|s| s == SLUG),
        "simple-токенизатор покрывает кириллицу, факт: {cyrillic:?}"
    );
    // AND-семантика одним запросом: оба токена обязаны быть в чанке.
    let both = backend
        .fulltext(&["railway".to_string(), "монолита".to_string()], 5)
        .await
        .expect("fts ok");
    assert!(
        both.iter().any(|s| s == SLUG),
        "AND по токенам, факт: {both:?}"
    );
    let absent = backend
        .fulltext(
            &["railway".to_string(), "несуществующийтокен".to_string()],
            5,
        )
        .await
        .expect("fts ok");
    assert!(
        absent.is_empty(),
        "AND с отсутствующим токеном пуст, факт: {absent:?}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn fts_query_failure_is_honest_error_not_silent_empty() {
    let Some((backend, pg)) = seeded_backend().await else {
        return;
    };
    // Индукция отказа: таблица чанков снесена — запрос обязан упасть Err,
    // а не вернуть тихое Ok(vec![]) («совпадений нет»).
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute("DROP TABLE search_chunks", &[])
            .await
            .expect("drop chunks");
    }
    let hits = backend.fulltext(&["railway".to_string()], 5).await;
    assert!(
        hits.is_err(),
        "отказ FTS должен быть честным Err, факт: {hits:?}"
    );
    pg.cleanup().await;
}

/// Корпус, проиндексированный первым бэкендом, находится вторым без
/// реиндексации; новый док доезжает дельтой (changed=1).
#[tokio::test]
async fn fulltext_covers_prefilled_corpus_and_post_reopen_delta() {
    let Some(pg) = pg_test("fts-prefill").await else {
        return;
    };
    let wiki_ab = |extra: Option<(&str, &str, &str)>| {
        let mut docs: HashMap<String, (String, String)> = HashMap::from([
            (
                SLUG_A.to_string(),
                (
                    "# A\n\nRailway деплой монолита идёт мержем.".to_string(),
                    "sha-a".into(),
                ),
            ),
            (
                SLUG_B.to_string(),
                (
                    "# B\n\nМонолит живёт на Railway, объём /data.".to_string(),
                    "sha-b".into(),
                ),
            ),
        ]);
        if let Some((slug, body, sha)) = extra {
            docs.insert(slug.to_string(), (body.to_string(), sha.to_string()));
        }
        Arc::new(FakeWiki { docs })
    };
    {
        let backend = PgSemanticBackend::open(
            pg.pool.clone(),
            wiki_ab(None),
            None,
            Arc::new(FixedEmbedder),
        )
        .await
        .expect("open #1");
        search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[SLUG_A, SLUG_B]).await;
        backend.sync_index(10).await.expect("corpus sync");
    }
    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        wiki_ab(Some((
            SLUG_C,
            "# C\n\nПреемпшен гасит low-приоритетные ходы по капу.",
            "sha-c",
        ))),
        None,
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("open #2 — поверх проиндексированного корпуса");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[SLUG_A, SLUG_B, SLUG_C]).await;
    let changed = backend.sync_index(10).await.expect("delta sync");
    assert_eq!(changed, 1, "дельта — только новый док");

    for (token, slug) in [
        ("railway", SLUG_A),
        ("объём", SLUG_B),
        ("преемпшен", SLUG_C),
    ] {
        let hits = backend.fulltext(&[token.to_string()], 5).await;
        assert!(
            hits.as_ref().expect("fts ok").iter().any(|s| s == slug),
            "полнотекст покрывает «{token}» (база и дельта), факт: {hits:?}"
        );
    }
    pg.cleanup().await;
}

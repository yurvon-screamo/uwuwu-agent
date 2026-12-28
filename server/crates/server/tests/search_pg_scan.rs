//! Пины стоимости запросов PG-поиска (uwuwu#3297): прогрев без сортировки
//! корпуса вики, пустой тик без прохода по search_chunks, батч-переписывание
//! чанков документа, кэш дайджестов задач. Крейт бинарный, lib-таргета нет:
//! модули search, wiki и db зеркалятся по #[path] (паттерн semantic_contract).

#![allow(dead_code)]

mod search;

#[allow(dead_code)]
#[path = "../src/wiki/append.rs"]
mod append;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
#[path = "../src/gherr.rs"]
mod gherr;
#[allow(dead_code)]
#[path = "../src/wiki/postgres_wiki.rs"]
mod postgres_wiki;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder, PgTest};
use search::wiki_mirror::mirror_wiki;
use std::collections::HashMap;
use std::sync::Arc;
use uwuwu_usecase::{IssueIndexSource, SemanticBackend, WikiRepo};
fn docs_of(items: &[(&str, &str)]) -> HashMap<String, (String, String)> {
    items
        .iter()
        .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
        .collect()
}

/// Бэкенд над фейком вики; состав вики зеркалится в wiki_docs (гейт
/// прогрева считает покрытие SQL anti-join, uwuwu#3297).
async fn open(
    pg: &PgTest,
    docs: HashMap<String, (String, String)>,
    issues: Option<Arc<dyn IssueIndexSource>>,
) -> PgSemanticBackend {
    mirror_wiki(&pg.pool, &docs).await;
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs });
    PgSemanticBackend::open(pg.pool.clone(), wiki, issues, Arc::new(FixedEmbedder))
        .await
        .expect("open")
}

/// Число узлов Sort в плане и буферы корня: метрика прогрева (uwuwu#3297).
async fn plan_sorts(pool: &deadpool_postgres::Pool, sql: &str) -> (usize, i64, i64) {
    let client = pool.get().await.expect("client");
    // simple_query: столбец типа json отдаётся текстом, параметров нет.
    let rows = client
        .simple_query(&format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}"))
        .await
        .expect("explain");
    let raw = rows
        .iter()
        .find_map(|m| match m {
            tokio_postgres::SimpleQueryMessage::Row(row) => row.get(0),
            _ => None,
        })
        .expect("строка плана");
    let plan: serde_json::Value = serde_json::from_str(raw).expect("plan json");
    let mut sorts = 0;
    let mut hit = 0;
    let mut read = 0;
    fn walk(n: &serde_json::Value, sorts: &mut usize, hit: &mut i64, read: &mut i64) {
        if n["Node Type"] == "Sort" {
            *sorts += 1;
        }
        *hit += n["Shared Hit Blocks"].as_i64().unwrap_or(0);
        *read += n["Shared Read Blocks"].as_i64().unwrap_or(0);
        for child in n["Plans"].as_array().unwrap_or(&Vec::new()) {
            walk(child, sorts, hit, read);
        }
    }
    walk(&plan[0]["Plan"], &mut sorts, &mut hit, &mut read);
    (sorts, hit, read)
}

/// Прогрев поиска не сортирует корпус вики: оба запроса прогрева (анти-джойн
/// wiki_docs к search_meta и список слугов с хешами) идут без узлов Sort.
/// Seq scan по wiki_docs допустим (узкие строки heap, content в TOAST).
#[tokio::test]
async fn warmup_queries_do_not_sort_wiki_corpus() {
    let Some(pg) = pg_test("warmup-no-sort").await else {
        return;
    };
    let mut docs = docs_of(&[
        ("Projects/x/A", "# A\n\nальфа"),
        ("Projects/x/B", "# B\n\nбета"),
    ]);
    docs.insert(
        "Projects/x/task-escape".to_string(),
        ("# C\n\nгамма".to_string(), "sha-c".to_string()),
    );
    let backend = open(&pg, docs, None).await;
    assert_eq!(backend.sync_index(10).await.expect("sync"), 3);

    let (uncovered_sorts, u_hit, u_read) =
        plan_sorts(&pg.pool, search::pg_state::UNCOVERED_SQL).await;
    let (shas_sorts, s_hit, s_read) = plan_sorts(&pg.pool, postgres_wiki::DOC_SHAS_SQL).await;
    eprintln!(
        "warmup plans: uncovered sorts={uncovered_sorts} hit={u_hit} read={u_read}; \
         doc_shas sorts={shas_sorts} hit={s_hit} read={s_read}"
    );
    use search::pg_state::UNCOVERED_SQL;
    assert_eq!(
        uncovered_sorts, 0,
        "анти-джойн прогрева без Sort: {UNCOVERED_SQL}"
    );
    assert_eq!(shas_sorts, 0, "doc_shas без Sort");
    pg.cleanup().await;
}

/// Тик синка без изменений не ходит в search_chunks: idx_scan PK не растёт.
#[tokio::test]
async fn empty_tick_does_not_touch_search_chunks() {
    let Some(pg) = pg_test("empty-tick").await else {
        return;
    };
    // Пул из одного соединения: бэкенд синка он же читает счётчики, и
    // отложенная статистика сбрасывается этим же бэкендом перед чтением
    // (pg_stat_force_next_flush). В общем пуле чужой бэкенд пишет свою
    // статистику позже чтения, и замер слепнет.
    let mut cfg = deadpool_postgres::Config::new();
    cfg.url = Some(pg.url.clone());
    cfg.pool = Some(deadpool_postgres::PoolConfig::new(1));
    let pool = cfg.create_pool(None, tokio_postgres::NoTls).expect("pool");
    let docs = docs_of(&[("Projects/x/A", "# A\n\nальфа-слог")]);
    mirror_wiki(&pool, &docs).await;
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs });
    let backend = PgSemanticBackend::open(pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    assert_eq!(backend.sync_index(10).await.expect("тик 1"), 1);

    async fn scans(pool: &deadpool_postgres::Pool, sql: &'static str) -> i64 {
        let client = pool.get().await.expect("client");
        client
            .batch_execute("SELECT pg_stat_force_next_flush()")
            .await
            .expect("flush");
        client
            .query_one(sql, &[])
            .await
            .expect("stat")
            .get::<_, i64>(0)
    }
    const ALL_SCANS: &str = "SELECT (SELECT coalesce(sum(idx_scan), 0)::bigint \
         FROM pg_stat_user_indexes WHERE relname = 'search_chunks') \
         + (SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'search_chunks')";
    const PKEY_SCANS: &str = "SELECT idx_scan FROM pg_stat_user_indexes \
         WHERE indexrelname = 'search_chunks_pkey'";

    backend.sync_index(10).await.expect("пустой тик до замера");
    let (before_pkey, before_all) = (
        scans(&pool, PKEY_SCANS).await,
        scans(&pool, ALL_SCANS).await,
    );
    assert_eq!(backend.sync_index(10).await.expect("тик 2"), 0);
    assert_eq!(backend.sync_index(10).await.expect("тик 3"), 0);
    let (pkey, all) = (
        scans(&pool, PKEY_SCANS).await - before_pkey,
        scans(&pool, ALL_SCANS).await - before_all,
    );
    eprintln!("empty tick: прирост pkey idx_scan={pkey}, search_chunks idx_scan+seq_scan={all}");
    assert_eq!(
        pkey, 0,
        "count(*) по PK на пустом тике: idx_scan search_chunks_pkey"
    );
    assert_eq!(
        all, 0,
        "ни один индекс и не seq scan search_chunks на пустом тике"
    );
    pool.close();
}

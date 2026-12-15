//! Perf-проба хранилищной части поиска (uwuwu#2216, NFT-2a): 25 тыс.
//! синтетических чанков в docker-PG, fulltext + HNSW по 30 запросов,
//! p95 без эмбеддинга не выше 200 мс. Ручной прогон:
//! TEST_DATABASE_URL=... cargo test --test pg_perf -- --ignored --nocapture

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
mod search;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder};
use std::sync::Arc;
use std::time::Instant;
use uwuwu_usecase::SemanticBackend;

#[tokio::test]
#[ignore] // docker PG + объём: ручной прогон, не CI-гейт по умолчанию
async fn storage_part_p95_under_200ms_on_25k_chunks() {
    let Some(pg) = pg_test("perf").await else {
        panic!("нужен TEST_DATABASE_URL для perf-пробы");
    };
    // 2500 доков × 10 чанков = 25 000 чанков, детерминированные векторы.
    {
        let mut client = pg.pool.get().await.expect("client");
        let tx = client.transaction().await.expect("tx");
        for doc in 0..2500 {
            let slug = format!("Experience/perf/doc-{doc}");
            for idx in 0..10 {
                let seed = (doc * 31 + idx * 7) as u64;
                let v: Vec<f32> = (0..768)
                    .map(|i| (((seed + i as u64) % 997) as f32 - 498.0) / 498.0)
                    .collect();
                let literal = format!(
                    "[{}]",
                    v.iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                );
                let text =
                    format!("чанок {idx} документа {doc} про поиск хранилище postgres векторы");
                tx.execute(
                    "INSERT INTO search_chunks (slug, idx, text, embedding) VALUES ($1,$2,$3,$4::text::halfvec)",
                    &[&slug.as_str(), &idx, &text.as_str(), &literal.as_str()],
                )
                .await
                .expect("insert chunk");
            }
        }
        tx.commit().await.expect("commit");
        client
            .simple_query("VACUUM ANALYZE search_chunks")
            .await
            .expect("vacuum");
    }
    let wiki = Arc::new(FakeWiki {
        docs: Default::default(),
    });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open backend");

    let mut fulltext_ms = Vec::new();
    let mut vector_ms = Vec::new();
    for i in 0..30 {
        let t = Instant::now();
        let hits = backend
            .fulltext(&["поиск".to_string(), "хранилище".to_string()], 5)
            .await
            .expect("fulltext");
        assert!(!hits.is_empty());
        fulltext_ms.push(t.elapsed().as_millis() as u64);
        let t = Instant::now();
        let hits = backend
            .search(&format!("запрос {i}"), 5)
            .await
            .expect("vector");
        assert!(!hits.is_empty());
        vector_ms.push(t.elapsed().as_millis() as u64);
    }
    let p95 = |mut v: Vec<u64>| {
        v.sort_unstable();
        v[v.len() * 95 / 100]
    };
    eprintln!(
        "perf 25k chunks: fulltext p95={}ms vector p95={}ms",
        p95(fulltext_ms.clone()),
        p95(vector_ms.clone())
    );
    assert!(p95(fulltext_ms) <= 200, "fulltext p95 выше 200 мс");
    assert!(p95(vector_ms) <= 200, "vector p95 выше 200 мс");
    pg.cleanup().await;
}

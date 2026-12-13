//! Миграционная матрица (uwuwu#2216, план §6 S1 / «Проверка»): пустая
//! схема даёт таблицы и версию, повтор идемпотентен, расхождение истории
//! refinery — громкий отказ, чужая размерность колонки — громкий отказ
//! открытия бэкенда, параллельные прогоны под advisory lock сходятся.

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
mod search;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder};
use std::sync::Arc;

async fn tables_and_version(pool: &deadpool_postgres::Pool) -> (i64, i32) {
    let client = pool.get().await.expect("client");
    let tables: i64 = client
        .query_one(
            "SELECT count(*) FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name IN \
             ('wiki_docs','wiki_doc_revisions','db_meta','search_chunks','search_meta',
              'tasks','task_comments','task_body_revisions','task_sessions','task_events','goals','server_state','attachments')",
            &[],
        )
        .await
        .expect("tables")
        .get(0);
    let version: i32 = client
        .query_one("SELECT max(version) FROM refinery_schema_history", &[])
        .await
        .expect("version")
        .get(0);
    (tables, version)
}

#[tokio::test]
async fn empty_schema_gets_tables_and_repeat_is_idempotent() {
    let Some(pg) = pg_test("migrations-empty").await else {
        return;
    };
    let (tables, version) = tables_and_version(&pg.pool).await;
    assert_eq!(
        tables, 13,
        "V1-V8 + V10 attachments применились на пустой БД"
    );
    assert_eq!(
        version, 10,
        "версия схемы V10 (attachments, #2374; V9 — каналы #2399)"
    );

    db::migrations::migrate(&pg.url)
        .await
        .expect("повтор идемпотентен");
    let (tables2, version2) = tables_and_version(&pg.pool).await;
    assert_eq!((tables2, version2), (tables, version));
    // Расширение vector в public — носитель типа для search_path тестов.
    let client = pg.pool.get().await.expect("client");
    let ext: String = client
        .query_one(
            "SELECT extname FROM pg_extension WHERE extname = 'vector'",
            &[],
        )
        .await
        .expect("extension row")
        .get(0);
    assert_eq!(ext, "vector");
    pg.cleanup().await;
}

#[tokio::test]
async fn divergent_history_refuses_loudly() {
    let Some(pg) = pg_test("migrations-divergent").await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute(
                "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) \
                 SELECT 99, 'V99__fake', applied_on, checksum FROM refinery_schema_history ORDER BY version DESC LIMIT 1",
                &[],
            )
            .await
            .expect("fake history row");
    }
    let err = db::migrations::migrate(&pg.url)
        .await
        .expect_err("расхождение истории обязано отказать");
    let text = err.to_string();
    assert!(
        text.contains("divergent") || text.contains("миграци"),
        "отказ называет причину: {text}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn wrong_vector_dimension_refuses_backend_open() {
    let Some(pg) = pg_test("migrations-dims").await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute(
                "ALTER TABLE search_chunks ALTER COLUMN embedding TYPE vector(512)",
                &[],
            )
            .await
            .expect("alter to foreign dims");
    }
    let wiki = Arc::new(FakeWiki {
        docs: Default::default(),
    });
    let err =
        match PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder)).await {
            Ok(_) => panic!("чужая размерность обязана отказать открытию"),
            Err(e) => e,
        };
    assert!(
        err.to_string().contains("размерность"),
        "отказ называет размерность: {err}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn parallel_migrations_converge() {
    let Some(pg) = pg_test("migrations-parallel").await else {
        return;
    };
    // Сброс истории поверх применённой схемы = состояние «два контейнера
    // rolling-деплоя на пустой БД»: оба прогона обязаны сойтись.
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute("DROP TABLE refinery_schema_history", &[])
            .await
            .ok();
        client
            .execute("DROP TABLE attachments, search_chunks, search_meta, wiki_doc_revisions, wiki_docs, db_meta, task_comments, task_body_revisions, task_sessions, task_events, goals, tasks, server_state CASCADE", &[])
            .await
            .expect("reset schema");
    }
    let (a, b) = tokio::join!(
        db::migrations::migrate(&pg.url),
        db::migrations::migrate(&pg.url),
    );
    a.expect("первый прогон");
    b.expect("второй прогон под тем же lock");
    let (tables, version) = tables_and_version(&pg.pool).await;
    assert_eq!(tables, 13);
    assert_eq!(version, 10);
    pg.cleanup().await;
}

//! Зеркало фейка вики в таблице `wiki_docs` для PG-тестов поиска
//! (uwuwu#3297): покрытие прогрева считается SQL anti-join `wiki_docs` к
//! `search_meta` (в проде вики — PostgresWiki на той же БД), поэтому
//! тестовой БД нужны те же слуги, что в FakeWiki.

use deadpool_postgres::Pool;
use std::collections::HashMap;

use crate::db;

/// Зеркало фейка вики в таблице `wiki_docs` (uwuwu#3297): покрытие
/// прогрева считается SQL anti-join `wiki_docs` к `search_meta` (в проде
/// вики — PostgresWiki на той же БД), поэтому тестовой БД нужны те же
/// слуги, что в FakeWiki. Таблица заменяется целиком: вызывать после
/// каждой смены состава `docs` фейка, от которой зависит гейт прогрева.
#[allow(dead_code)]
pub async fn mirror_wiki(pool: &Pool, docs: &HashMap<String, (String, String)>) {
    let mut client = pool.get().await.expect("client");
    let tx = client.transaction().await.expect("tx");
    tx.execute("DELETE FROM wiki_docs", &[])
        .await
        .expect("wipe");
    for (slug, (md, _)) in docs {
        let hash = db::doc_hash(md);
        tx.execute(
            "INSERT INTO wiki_docs (slug, content, doc_hash) VALUES ($1, $2, $3)",
            &[&slug, &md, &hash],
        )
        .await
        .expect("mirror doc");
    }
    tx.commit().await.expect("commit");
}

/// Та же зеркализация по слугам (содержимое не нужно гейту прогрева).
#[allow(dead_code)]
pub async fn mirror_wiki_slugs(pool: &Pool, slugs: &[&str]) {
    let docs: HashMap<String, (String, String)> = slugs
        .iter()
        .map(|slug| (slug.to_string(), ("# mirror".to_string(), String::new())))
        .collect();
    mirror_wiki(pool, &docs).await;
}

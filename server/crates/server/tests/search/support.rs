//! Общий бойлерплейк интеграционных тестов семантики: фейк вики-репо,
//! фиксированный мок-эмбеддер, PG-тестовая БД (uwuwu#2216).
//! Дублировать это в каждом тест-файле — identical-code smell (#1473).

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use deadpool_postgres::Pool;
use uwuwu_usecase::{UsecaseResult, WikiRepo};

use super::semantic::{search_dims, Embedder};
use crate::db;

/// Фейк вики-репо: (markdown, git-sha) по слагу.
pub struct FakeWiki {
    pub docs: HashMap<String, (String, String)>,
}

#[async_trait]
impl WikiRepo for FakeWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.docs.get(slug).map(|(md, _)| md.clone()))
    }

    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        Ok(self
            .docs
            .keys()
            .filter(|slug| slug.starts_with(prefix))
            .cloned()
            .collect())
    }

    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(self
            .docs
            .iter()
            .map(|(slug, (_, sha))| (slug.clone(), sha.clone()))
            .collect())
    }

    async fn write_doc(&self, _slug: &str, _content: &str, _message: &str) -> UsecaseResult<()> {
        Ok(())
    }

    async fn append_doc(
        &self,
        _slug: &str,
        _line: &str,
        _message: &str,
        _now: &str,
    ) -> UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Ok(uwuwu_usecase::AppendOutcome {
            lines: 0,
            fm: uwuwu_usecase::fm_guard::AppendFm::NoHeader,
        })
    }
}

/// Фиксированный мок-эмбеддер: детерминированный вектор по тексту
/// (splitmix64 от FNV-1a). Нулевые векторы здесь вырождены (#2612):
/// косинус нулевого вектора не определён, HNSW-граф на тождественных
/// нулях не связывается до VACUUM — и прежняя фикстура маскировала это
/// синхронным VACUUM в проде. Реальный эмбеддер нулей не возвращает.
/// Эмбеддинги — внешний unmanaged-dep, мок трейта — штатный приём тестов.
pub struct FixedEmbedder;

fn vec_for(text: &str) -> Vec<f32> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut x = h;
    let mut next = move || {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    (0..search_dims())
        .map(|_| (next() % 2000) as f32 / 1000.0 - 1.0)
        .collect()
}

#[async_trait]
impl Embedder for FixedEmbedder {
    async fn embed_docs(&self, docs: &[(String, String)]) -> UsecaseResult<Vec<Vec<f32>>> {
        Ok(docs.iter().map(|(_, text)| vec_for(text)).collect())
    }

    async fn embed_query(&self, query: &str) -> UsecaseResult<Vec<f32>> {
        Ok(vec_for(query))
    }
}

/// Изолированная тестовая БД на том же локальном инстансе: своя база на
/// тест (миграции и расширение vector живут в ней), DROP в cleanup.
/// Без TEST_DATABASE_URL — None (SKIP с именем), под CI — паника:
/// молчаливый пропуск PG-слоя запрещён (класс #2096, план #2216).
/// Хост обязан быть локальным: боевой инстанс тестами не трогается (NFT-9).
pub struct PgTest {
    pub pool: Pool,
    /// DSN тестовой БД (миграции и матрицы).
    pub url: String,
    dbname: String,
    admin_url: String,
}

pub async fn pg_test(label: &str) -> Option<PgTest> {
    pg_test_target(label, None).await
}

/// Та же изолированная БД, но миграции применены только до `version`:
/// нога заполненного апгрейда (seed старой формы, затем `migrate` до головы).
pub async fn pg_test_at(label: &str, version: u32) -> Option<PgTest> {
    pg_test_target(label, Some(version)).await
}

async fn pg_test_target(label: &str, version: Option<u32>) -> Option<PgTest> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!(
                    "TEST_DATABASE_URL обязателен под CI (PG-тесты #2216 не пропускаются молча)"
                );
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — PG-тест «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан указывать на локальный инстанс (NFT-9): {}",
        redact(&url)
    );
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let clean_label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Имя ≤63 байт: Postgres обрезает идентификаторы, pid+nanos обязаны влезать (#2750).
    let dbname = format!(
        "uwuwu_t_{}_{}_{nanos}",
        &clean_label[..clean_label.len().min(24)],
        std::process::id()
    );
    let admin = db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = replace_dbname(&url, &dbname);
    let pool = db::open_pool(&test_url).expect("test pool");
    let migrated = match version {
        Some(v) => db::migrations::migrate_to(&test_url, v).await,
        None => db::migrations::migrate(&test_url).await,
    };
    migrated.expect("миграции на тестовой БД");
    Some(PgTest {
        pool,
        url: test_url,
        dbname,
        admin_url: url,
    })
}

impl PgTest {
    /// Снести тестовую БД: пул закрыт, соединения добиты FORCE.
    pub async fn cleanup(self) {
        self.pool.close();
        if let Ok(admin) = db::open_pool(&self.admin_url) {
            if let Ok(client) = admin.get().await {
                let _ = client
                    .execute(
                        &format!("DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)", self.dbname),
                        &[],
                    )
                    .await;
            }
            admin.close();
        }
    }
}

fn redact(url: &str) -> String {
    match url.find('@') {
        Some(at) => format!(
            "{}***@{}",
            &url[..url.find("://").map(|i| i + 3).unwrap_or(0)],
            &url[at + 1..]
        ),
        None => url.to_string(),
    }
}

/// DSN с заменённым именем базы (последний сегмент пути до '?').
fn replace_dbname(url: &str, dbname: &str) -> String {
    let (base, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match base.rfind('/') {
        Some(i) => format!("{}/{dbname}{query}", &base[..i]),
        None => url.to_string(),
    }
}

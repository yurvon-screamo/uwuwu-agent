//! Общий бойлерплейк интеграционных тестов семантики: фейк вики-репо,
//! фиксированный мок-эмбеддер, PG-тестовая БД (uwuwu#2216).
//! Дублировать это в каждом тест-файле — identical-code smell (#1473).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use deadpool_postgres::Pool;
use uwuwu_usecase::{UsecaseResult, WikiRepo};

use super::pg_backend::PgSemanticBackend;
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
        // Порядок по слагу, как продовый ORDER BY slug (детерминизм пинов):
        // случайный порядок HashMap делал позицию сбойной единицы лотереей.
        let mut shas: Vec<(String, String)> = self
            .docs
            .iter()
            .map(|(slug, (_, sha))| (slug.clone(), sha.clone()))
            .collect();
        shas.sort();
        Ok(shas)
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

/// Режимы отказа дубля эмбеддера (uwuwu#2773): падение по слагу, на всех
/// вызовах или через раз по счётчику вызовов `embed_docs`.
#[derive(Clone)]
pub enum FlakyMode {
    AlwaysFail,
    EveryOtherFail,
    FailSlug(String),
    FailSlugs(Vec<String>),
}

#[derive(Default)]
struct FlakyState {
    failed_calls: usize,
    call_index: usize,
    fixed: bool,
    journal: Vec<(String, bool)>,
}

/// Эмбеддер с настраиваемым отказом на `embed_docs`: считает неудачные
/// вызовы и ведёт журнал (слаг, успех) по каждому документу вызова —
/// пины изоляции #2773 доказывают по журналу, что после сбойного вызова
/// проход продолжил остальные единицы. `fix()` переворачивает дубль в
/// здоровый режим («эмбеддер починен») без пересоздания бэкенда.
pub struct FlakyEmbedder {
    mode: FlakyMode,
    state: Arc<Mutex<FlakyState>>,
}

impl FlakyEmbedder {
    pub fn new(mode: FlakyMode) -> Self {
        Self {
            mode,
            state: Arc::new(Mutex::new(FlakyState::default())),
        }
    }

    pub fn fail_slug(slug: &str) -> Self {
        Self::new(FlakyMode::FailSlug(slug.to_string()))
    }

    pub fn fail_slugs(slugs: &[&str]) -> Self {
        Self::new(FlakyMode::FailSlugs(
            slugs.iter().map(|s| s.to_string()).collect(),
        ))
    }

    pub fn failed_calls(&self) -> usize {
        self.state.lock().expect("flaky lock").failed_calls
    }

    pub fn journal(&self) -> Vec<(String, bool)> {
        self.state.lock().expect("flaky lock").journal.clone()
    }

    pub fn fix(&self) {
        self.state.lock().expect("flaky lock").fixed = true;
    }
}

#[async_trait]
impl Embedder for FlakyEmbedder {
    async fn embed_docs(&self, docs: &[(String, String)]) -> UsecaseResult<Vec<Vec<f32>>> {
        let fail = {
            let mut state = self.state.lock().expect("flaky lock");
            let fail = if state.fixed {
                false
            } else {
                match &self.mode {
                    FlakyMode::AlwaysFail => true,
                    FlakyMode::FailSlug(slug) => docs.iter().any(|(s, _)| s == slug),
                    FlakyMode::FailSlugs(slugs) => docs.iter().any(|(s, _)| slugs.contains(s)),
                    FlakyMode::EveryOtherFail => {
                        let fail = state.call_index.is_multiple_of(2);
                        state.call_index += 1;
                        fail
                    }
                }
            };
            if fail {
                state.failed_calls += 1;
            }
            state
                .journal
                .extend(docs.iter().map(|(slug, _)| (slug.clone(), !fail)));
            fail
        };
        if fail {
            return Err(db::err(
                "flaky embedder: simulated transport failure".to_string(),
            ));
        }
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

/// Карта доков для FakeWiki из пар (слуг, markdown); хеш — производный от слуга.
pub fn docs_of(items: &[(&str, &str)]) -> HashMap<String, (String, String)> {
    items
        .iter()
        .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
        .collect()
}

/// Бэкенд над фейком вики; состав вики зеркалится в wiki_docs (гейт
/// прогрева считает покрытие SQL по wiki_docs, uwuwu#3297).
pub async fn open_backend(
    pg: &PgTest,
    docs: HashMap<String, (String, String)>,
    issues: Option<Arc<dyn uwuwu_usecase::IssueIndexSource>>,
) -> PgSemanticBackend {
    super::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs });
    PgSemanticBackend::open(pg.pool.clone(), wiki, issues, Arc::new(FixedEmbedder))
        .await
        .expect("open")
}

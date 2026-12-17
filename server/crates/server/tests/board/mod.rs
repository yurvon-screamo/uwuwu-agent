//! Зеркало src/board для интеграционных тестов (паттерн tests/wiki/mod.rs).
//! Подмодули fields/repo подхватываются из src/board рядом с зеркалируемым файлом.

#[path = "../../src/board/mod.rs"]
pub mod inner;

pub mod tick_state_stub;

// PG-хелперы доски: своя БД на тест (паттерн wiki_pg_contract).
use crate::db;
pub use inner::PostgresBoard;
pub async fn pg_board(
    label: &str,
) -> Option<(PostgresBoard, deadpool_postgres::Pool, String, String)> {
    pg_board_at(label, None).await
}

/// Доска на схеме ровно версии `version` (None — голова): нога
/// до-миграционных дорожек и заполненных апгрейдов (#2495).
pub async fn pg_board_at(
    label: &str,
    version: Option<u32>,
) -> Option<(PostgresBoard, deadpool_postgres::Pool, String, String)> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #1531)");
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — тест доски «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан быть локальным"
    );
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    // Имя ≤63 байт: Postgres обрезает идентификаторы, pid+nanos обязаны влезать (#2750).
    let dbname = format!(
        "uwuwu_b_{}_{}_{nanos}",
        &label[..label.len().min(24)],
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
    match version {
        Some(v) => db::migrations::migrate_to(&test_url, v)
            .await
            .expect("миграции до версии"),
        None => db::migrations::migrate(&test_url).await.expect("миграции"),
    }
    let pool = db::open_pool(&test_url).expect("test pool");
    let board = PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    );
    Some((board, pool, dbname, url))
}

pub fn replace_dbname(url: &str, dbname: &str) -> String {
    let (base, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match base.rfind('/') {
        Some(i) => format!("{}/{dbname}{query}", &base[..i]),
        None => url.to_string(),
    }
}

/// Фейковая проба доставки ветки (#2610) для PG-пинов гейта:
/// исход переключается между arrange-шагами, вызовы пишутся для
/// пинов «проба не звалась».
pub struct ProbeStub {
    pub outcome: std::sync::Arc<std::sync::Mutex<uwuwu_usecase::BranchDelivery>>,
    pub calls: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
}

impl ProbeStub {
    pub fn new(outcome: uwuwu_usecase::BranchDelivery) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            outcome: std::sync::Arc::new(std::sync::Mutex::new(outcome)),
            calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        })
    }
    pub fn set(&self, outcome: uwuwu_usecase::BranchDelivery) {
        *self.outcome.lock().expect("outcome") = outcome;
    }
    pub fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().expect("calls").clone()
    }
}

#[async_trait::async_trait]
impl uwuwu_usecase::BranchDeliveryProbe for ProbeStub {
    async fn probe(
        &self,
        board: &str,
        branch: &str,
        _number: u64,
        _pr_url: Option<&str>,
    ) -> uwuwu_usecase::BranchDelivery {
        self.calls
            .lock()
            .expect("calls")
            .push((board.to_string(), branch.to_string()));
        self.outcome.lock().expect("outcome").clone()
    }
}

/// Заготовка Undelivered для пинов гейта доставки (#2610).
pub fn undelivered_probe() -> uwuwu_usecase::BranchDelivery {
    uwuwu_usecase::BranchDelivery::Undelivered {
        ahead: 1,
        form: "remote".to_string(),
        main: "master".to_string(),
    }
}

pub async fn cleanup(pool: deadpool_postgres::Pool, dbname: String, admin_url: String) {
    pool.close();
    if let Ok(admin) = db::open_pool(&admin_url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
        admin.close();
    }
}

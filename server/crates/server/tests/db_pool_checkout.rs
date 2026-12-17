//! Живой пин эмиссии лога checkout пула (#2491, UC-1): пул размера 1 на
//! настоящем PG, единственный коннект занят — второй checkout обязан
//! оставить событие db.pool_checkout_failed (ошибка по wait_timeout пина)
//! или db.pool_checkout_slow (успех дольше порога 1 с) с полями снимка.
//! Захват tracing — Layer в глобальный subscriber (паттерн
//! semantic_comments.rs); прогон — server/ops/pg-test.sh / TEST_DATABASE_URL
//! по стендовому паттерну (скип без env вне CI, паника под CI).

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use std::fmt::Debug;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;

use deadpool_postgres::Pool;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;

// ——— захват событий checkout ———

#[derive(Clone, Debug, Default)]
struct CheckoutEvent {
    event: String,
    ctx: String,
    error: String,
    wait_ms: Option<u64>,
    size: Option<u64>,
    max_size: Option<u64>,
    available: Option<u64>,
    waiting: Option<u64>,
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CheckoutEvent>>>);

static CAPTURE: OnceLock<Capture> = OnceLock::new();

fn capture() -> &'static Capture {
    CAPTURE.get_or_init(Capture::default)
}

fn init_subscriber() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(capture().clone()),
        )
        .expect("один глобальный subscriber на бинарник теста");
    });
}

#[derive(Default)]
struct Visitor {
    out: CheckoutEvent,
}

fn parse_u64(s: &str) -> Option<u64> {
    s.trim().trim_matches('"').parse().ok()
}

impl Visitor {
    fn set_num(&mut self, name: &str, v: u64) {
        match name {
            "wait_ms" => self.out.wait_ms = Some(v),
            "size" => self.out.size = Some(v),
            "max_size" => self.out.max_size = Some(v),
            "available" => self.out.available = Some(v),
            "waiting" => self.out.waiting = Some(v),
            _ => {}
        }
    }
    fn set_str(&mut self, name: &str, v: &str) {
        match name {
            "event" => self.out.event = v.trim_matches('"').to_string(),
            "ctx" => self.out.ctx = v.trim_matches('"').to_string(),
            "error" => self.out.error = v.trim_matches('"').to_string(),
            _ => {
                if let Some(n) = parse_u64(v) {
                    self.set_num(name, n);
                }
            }
        }
    }
}

impl Visit for Visitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.set_str(field.name(), value);
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set_num(field.name(), value);
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        if value >= 0 {
            self.set_num(field.name(), value as u64);
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.set_str(field.name(), &format!("{value:?}"));
    }
}

impl<S> Layer<S> for Capture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut v = Visitor::default();
        event.record(&mut v);
        if v.out.event.starts_with("db.pool_checkout_") {
            self.0.lock().expect("lock").push(v.out);
        }
    }
}

fn events_for(ctx: &str) -> Vec<CheckoutEvent> {
    capture()
        .0
        .lock()
        .expect("lock")
        .iter()
        .filter(|e| e.ctx == ctx)
        .cloned()
        .collect()
}

// ——— стендовый PG: своя БД на тест, без миграций (нужен только checkout) ———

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

async fn test_db(label: &str) -> Option<(String, String, String)> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #2491)");
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — пин checkout «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан быть локальным (NFT-9)"
    );
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    // Имя ≤63 байт: Postgres обрезает идентификаторы, pid+nanos обязаны влезать (#2750).
    let dbname = format!(
        "uwuwu_co_{}_{}_{nanos}",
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
    Some((replace_dbname(&url, &dbname), dbname, url))
}

async fn drop_db(dbname: String, admin_url: String) {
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

fn size_one_pool(url: &str, wait_timeout: Duration) -> Pool {
    let mut cfg = deadpool_postgres::Config::new();
    cfg.url = Some(url.to_string());
    cfg.builder(tokio_postgres::NoTls)
        .expect("pool builder")
        .max_size(1)
        .wait_timeout(Some(wait_timeout))
        .runtime(deadpool_postgres::Runtime::Tokio1)
        .build()
        .expect("size-1 pool")
}

/// #2491: ошибка checkout — ERROR db.pool_checkout_failed; waiting в
/// одиночном ожидании равен 0 по зафиксированной семантике снимка
/// (status после завершения get(), себя не включает).
#[tokio::test]
async fn checkout_timeout_emits_failed_event() {
    let Some((url, dbname, admin_url)) = test_db("failed").await else {
        return;
    };
    init_subscriber();
    let pool = size_one_pool(&url, Duration::from_millis(300));
    let _holder = pool.get().await.expect("holder client");
    let err = db::checkout(&pool, "pin.failed")
        .await
        .expect_err("единственный коннект занят — checkout обязан упасть по wait_timeout");
    assert_eq!(
        db::pool_error_kind(&err),
        "timeout",
        "вариант ошибки: {err:?}"
    );
    let events = events_for("pin.failed");
    assert_eq!(events.len(), 1, "одно событие failed: {events:?}");
    let e = &events[0];
    assert_eq!(e.event, "db.pool_checkout_failed");
    assert_eq!(e.error, "timeout");
    assert_eq!(e.waiting, Some(0), "waiting без себя: {e:?}");
    assert_eq!(e.size, Some(1));
    assert_eq!(e.max_size, Some(1));
    assert_eq!(e.available, Some(0));
    assert!(
        e.wait_ms.unwrap_or(0) >= 250,
        "wait_ms у таймаута пина ~300: {e:?}"
    );
    drop(_holder);
    pool.close();
    drop_db(dbname, admin_url).await;
}

/// #2491: медленный успех (занят дольше порога ворна, освобождён до
/// wait_timeout пула) — WARN db.pool_checkout_slow на полученном коннекте.
#[tokio::test]
async fn checkout_slow_success_emits_slow_event() {
    let Some((url, dbname, admin_url)) = test_db("slow").await else {
        return;
    };
    init_subscriber();
    let pool = size_one_pool(&url, Duration::from_secs(5));
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let holder_pool = pool.clone();
    let holder = tokio::spawn(async move {
        let client = holder_pool.get().await.expect("holder client");
        let _ = tx.send(());
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        drop(client);
    });
    rx.await.expect("holder взял коннект");
    let client = db::checkout(&pool, "pin.slow")
        .await
        .expect("коннект освободился внутри wait_timeout пина");
    client
        .query_one("SELECT 1", &[])
        .await
        .expect("полученный коннект живой");
    let events = events_for("pin.slow");
    assert_eq!(events.len(), 1, "одно событие slow: {events:?}");
    let e = &events[0];
    assert_eq!(e.event, "db.pool_checkout_slow");
    assert!(
        e.wait_ms.unwrap_or(0) > 1_000,
        "wait_ms дольше порога 1 с: {e:?}"
    );
    assert_eq!(e.size, Some(1));
    assert_eq!(e.max_size, Some(1));
    assert_eq!(e.waiting, Some(0), "waiting без себя: {e:?}");
    drop(client);
    holder.await.expect("holder task");
    pool.close();
    drop_db(dbname, admin_url).await;
}

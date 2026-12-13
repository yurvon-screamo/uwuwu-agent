//! Слой PostgreSQL вики и поиска (uwuwu#2216): пул, миграции под
//! advisory lock, общие хелперы хэшей. Адаптеры (wiki/postgres_wiki,
//! search/pg_backend) ходят через этот модуль; DSN — только из env
//! DATABASE_URL (Secrets), в код и логи значение не пишется.

pub mod migrations;

use deadpool_postgres::{Pool, Runtime};
use std::time::Duration;
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// Ключ advisory lock миграций и импорта: один замок на обе фазы бута,
/// rolling deploy с двумя контейнерами не импортирует дважды.
pub const BOOT_LOCK_KEY: i64 = 2_216_001;

/// Ошибка слоя db в терминах юзкейса: носитель состояния, не доска.
pub fn err(msg: String) -> UsecaseError {
    UsecaseError::State(format!("pg: {msg}"))
}

pub fn map_err<E: std::fmt::Debug>(e: E) -> UsecaseError {
    err(format!("{e:?}"))
}

/// Открытие пула по DSN. TLS не заводится: соединение идёт по приватной
/// сети Railway; TLS-URL без коннектора упадёт на первом запросе громко.
pub fn open_pool(database_url: &str) -> UsecaseResult<Pool> {
    let mut pool_cfg = deadpool_postgres::Config::new();
    pool_cfg.url = Some(database_url.to_string());
    pool_cfg.connect_timeout = Some(Duration::from_secs(
        uwuwu_usecase::runtime_values::db_connect_timeout_secs(),
    ));
    let pool = pool_cfg
        .builder(tokio_postgres::NoTls)
        .map_err(map_err)?
        .max_size(uwuwu_usecase::runtime_values::db_pool_size())
        // #2448: без wait-таймаута исчерпание пула вешает все аутентифицированные
        // пути навсегда и молча (инцидент 2026-12-14: доска/MCP висели при
        // полностью idle PG). Таймаут превращает это в громкую ошибку Timeout.
        .wait_timeout(Some(Duration::from_secs(15)))
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(map_err)?;
    Ok(pool)
}

/// Локальные таймауты транзакции из [db]: statement на время транзакции,
/// lock — на время ожидания блокировок (SELECT ... FOR UPDATE).
pub async fn set_local_timeouts(tx: &deadpool_postgres::Transaction<'_>) -> UsecaseResult<()> {
    let stmt_ms = uwuwu_usecase::runtime_values::db_statement_timeout_ms();
    let lock_s = uwuwu_usecase::runtime_values::db_lock_timeout_secs();
    tx.batch_execute(&format!(
        "SET LOCAL statement_timeout = '{stmt_ms}ms'; SET LOCAL lock_timeout = '{lock_s}s'"
    ))
    .await
    .map_err(map_err)
}

/// Текущий unix-ms (ревизии и метки времени).
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Токен версии дока: первые 40 hex sha256 контента (проходит is_sha40).
pub fn doc_hash(content: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(content.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..40].to_string()
}

/// Отпечаток строки ревизии: 40 hex от sha256(slug|op|created_at_ms|before|after).
pub fn revision_rev(
    slug: &str,
    op: &str,
    created_at_ms: i64,
    rev_before: Option<&str>,
    rev_after: Option<&str>,
) -> String {
    use sha2::Digest;
    let input = format!(
        "{slug}|{op}|{created_at_ms}|{}|{}",
        rev_before.unwrap_or(""),
        rev_after.unwrap_or("")
    );
    let digest = sha2::Sha256::digest(input.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..40].to_string()
}

/// Запрос на вставку ревизии внутри транзакции вызывающего: пост-образ
/// операции (content после; у delete — NULL), rev_before/rev_after —
/// doc_hash до и после (NULL на соответствующей границе).
#[allow(clippy::too_many_arguments)]
pub async fn insert_revision(
    tx: &deadpool_postgres::Transaction<'_>,
    slug: &str,
    op: &str,
    rev_before: Option<&str>,
    rev_after: Option<&str>,
    content: Option<&str>,
    message: &str,
) -> UsecaseResult<String> {
    let created_ms = now_ms();
    let rev = revision_rev(slug, op, created_ms, rev_before, rev_after);
    tx.execute(
        "INSERT INTO wiki_doc_revisions (rev, slug, op, rev_before, rev_after, content, message, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, to_timestamp($8::bigint::double precision / 1000.0))",
        &[
            &rev,
            &slug,
            &op,
            &rev_before,
            &rev_after,
            &content,
            &message,
            &created_ms,
        ],
    )
    .await
    .map_err(map_err)?;
    Ok(rev)
}

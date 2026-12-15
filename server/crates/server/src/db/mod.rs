//! Слой PostgreSQL вики и поиска (uwuwu#2216): пул, миграции под
//! advisory lock, общие хелперы хэшей. Адаптеры (wiki/postgres_wiki,
//! search/pg_backend) ходят через этот модуль; DSN — только из env
//! DATABASE_URL (Secrets), в код и логи значение не пишется.

pub mod migrations;

use deadpool_postgres::{Object, Pool, PoolError, Runtime};
use std::time::{Duration, Instant};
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
    // Метка сессий приложения (#2612): без неё pg_stat_activity не отличает
    // приложение от ручного psql — в инциденте исчерпания пула (#2448)
    // диагностика строила догадки.
    pool_cfg.application_name = Some("uwuwu-server".to_string());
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

/// Порог медленного checkout (#2491, UC-1): успех получения коннекта
/// дольше этого пишем WARN, ошибку получения — ERROR всегда.
pub const CHECKOUT_SLOW_THRESHOLD: Duration = Duration::from_millis(1_000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckoutLevel {
    Silent,
    Slow,
    Failed,
}

/// Чистое решение об уровне лога по (ожидание, исход) — юнит-пины без PG.
fn checkout_level(wait: Duration, failed: bool) -> CheckoutLevel {
    if failed {
        CheckoutLevel::Failed
    } else if wait > CHECKOUT_SLOW_THRESHOLD {
        CheckoutLevel::Slow
    } else {
        CheckoutLevel::Silent
    }
}

/// Вариант ошибки пула одним словом: в лог и в reason пробы уходит только
/// вариант, не Debug с содержимым сервера и не DSN (#2491).
pub fn pool_error_kind(e: &PoolError) -> &'static str {
    match e {
        PoolError::Timeout(_) => "timeout",
        PoolError::Backend(_) => "backend",
        PoolError::Closed => "closed",
        PoolError::NoRuntimeSpecified => "no_runtime",
        PoolError::PostCreateHook(_) => "post_create_hook",
    }
}

/// Точка взятия коннекта прод-кода (#2491, UC-1): замеряет ожидание
/// `pool.get()`, медленный успех — WARN `db.pool_checkout_slow`, любая
/// ошибка — ERROR `db.pool_checkout_failed`, сырая ошибка deadpool
/// возвращается вызывающему (конвертация остаётся у точек вызова).
/// Осознанное исключение — проба GET /ready (api/http.rs): её бюджет
/// несовместим с `pool.get()`, поэтому она берёт коннект через
/// `timeout_get` напрямую и логирует свой отказ тем же событием
/// `db.pool_checkout_failed` с `ctx = "api.ready"`.
///
/// Момент снимка: `pool.status()` — ПОСЛЕ завершения `get()`. Поле
/// `waiting` себя НЕ включает (на slow-success ожидающий стал держателем,
/// на error-пути счётчик снят внутри `timeout_get` до возврата сюда), и
/// в одиночном ожидании `waiting` == 0 в обеих ветках и равенство нулю
/// очередь не отрицает; различители — `wait_ms`, вариант исхода,
/// `size`/`max_size`, `available`. `ctx` — статический лейбл модуля.
pub async fn checkout(pool: &Pool, ctx: &'static str) -> Result<Object, PoolError> {
    let started = Instant::now();
    let result = pool.get().await;
    // Порог сравниваем с исходным elapsed(): реконструкция из усечённых
    // миллисекунд занижала ожидание почти на 1 мс и классифицировала
    // wait в (1000, 1001) мс как Silent (Low ревью #2491).
    let wait = started.elapsed();
    let wait_ms = wait.as_millis().min(u128::from(u64::MAX)) as u64;
    let status = pool.status();
    match checkout_level(wait, result.is_err()) {
        CheckoutLevel::Silent => {}
        CheckoutLevel::Slow => {
            tracing::warn!(
                event = "db.pool_checkout_slow",
                ctx = %ctx,
                wait_ms,
                size = status.size,
                max_size = status.max_size,
                available = status.available,
                waiting = status.waiting,
                "slow pool checkout"
            );
        }
        CheckoutLevel::Failed => {
            let error = match &result {
                Err(e) => pool_error_kind(e),
                Ok(_) => "unknown",
            };
            tracing::error!(
                event = "db.pool_checkout_failed",
                ctx = %ctx,
                wait_ms,
                size = status.size,
                max_size = status.max_size,
                available = status.available,
                waiting = status.waiting,
                error,
                "pool checkout failed"
            );
        }
    }
    result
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

#[cfg(test)]
mod tests {
    use super::*;

    /// #2491 UC-1: уровень лога по (wait, исход) — чистые пины решения;
    /// живую эмиссию пинит PG-тест tests/db_pool_checkout.rs.
    #[test]
    fn checkout_level_by_wait_and_outcome() {
        let fast = Duration::from_millis(5);
        let at_threshold = CHECKOUT_SLOW_THRESHOLD;
        let slow = CHECKOUT_SLOW_THRESHOLD + Duration::from_millis(1);
        assert_eq!(checkout_level(fast, false), CheckoutLevel::Silent);
        assert_eq!(checkout_level(at_threshold, false), CheckoutLevel::Silent);
        assert_eq!(checkout_level(slow, false), CheckoutLevel::Slow);
        // Граница порога по исходному elapsed, не по усечённым мс (Low #2491):
        // (1000, 1001) мс — уже Slow.
        let just_over = CHECKOUT_SLOW_THRESHOLD + Duration::from_micros(1);
        assert_eq!(checkout_level(just_over, false), CheckoutLevel::Slow);
        assert_eq!(checkout_level(fast, true), CheckoutLevel::Failed);
        assert_eq!(checkout_level(slow, true), CheckoutLevel::Failed);
    }
}

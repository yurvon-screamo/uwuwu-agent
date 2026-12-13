//! Миграции схемы (refinery, встроены в бинарь): применяются на старте
//! до подъёма MCP под advisory lock — rolling deploy допускает два
//! контейнера, второй ждёт и видит применённое. Расхождение истории —
//! громкий отказ старта. Down-миграций нет: откат — повторный импорт
//! из замороженного git-архива хаба.
//!
//! Прогон идёт на прямом tokio-postgres соединении: AsyncMigrate у
//! refinery реализован для Client, а не для deadpool-обёртки пула.

use super::{err, map_err, BOOT_LOCK_KEY};
use refinery::embed_migrations;
use std::str::FromStr;
use uwuwu_usecase::UsecaseResult;

embed_migrations!("migrations");

/// Применить миграции по DSN под advisory lock на отдельной сессии.
pub async fn migrate(database_url: &str) -> UsecaseResult<()> {
    run(database_url, refinery::Target::Latest).await
}

/// Только тестовая нога; прод идёт через `migrate`.
#[allow(dead_code)]
pub async fn migrate_to(database_url: &str, version: u32) -> UsecaseResult<()> {
    run(database_url, refinery::Target::Version(version)).await
}

async fn run(database_url: &str, target: refinery::Target) -> UsecaseResult<()> {
    let config = tokio_postgres::Config::from_str(database_url)
        .map_err(|e| err(format!("DATABASE_URL не парсится: {e}")))?;
    let (mut client, connection) = config
        .connect(tokio_postgres::NoTls)
        .await
        .map_err(map_err)?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let lock_secs = uwuwu_usecase::runtime_values::db_lock_timeout_secs();
    client
        .simple_query(&format!(
            "SET lock_timeout = '{lock_secs}s'; SELECT pg_advisory_lock({BOOT_LOCK_KEY})"
        ))
        .await
        .map_err(map_err)?;
    let result = migrations::runner()
        .set_target(target)
        .set_abort_divergent(true)
        .run_async(&mut client)
        .await
        .map_err(|e| {
            err(format!(
                "миграции схемы не применены (история refinery расходится с бинарём?): {e}"
            ))
        });
    let _ = client
        .simple_query(&format!("SELECT pg_advisory_unlock({BOOT_LOCK_KEY})"))
        .await;
    result?;
    tracing::info!(event = "db.migrations.done", "Миграции схемы применены");
    Ok(())
}

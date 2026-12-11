//! Одноразовый импорт вики из замороженного git-архива хаба (uwuwu#2216,
//! срезы S4/S5): один tarball, markdown-доки в одной транзакции,
//! контрольная сверка каждого дока, метка в db_meta. Повтор определяет
//! метка db_meta.wiki_import_sha, а не непустота таблицы. Сносится
//! в срезе S6 вместе с wiki/archive.rs.

use crate::db;
use deadpool_postgres::Pool;
use std::time::Instant;
use uwuwu_usecase::UsecaseResult;

pub const IMPORT_MARKER_KEY: &str = "wiki_import_sha";

/// HTTP-клиент загрузки архива: таймаут — ключ [github] docs_grep_timeout_secs.
pub fn archive_http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(
            uwuwu_usecase::runtime_values::docs_grep_timeout_secs(),
        ))
        .build()
        .expect("reqwest client")
}

/// Метка выполненного импорта (sha архива), если есть.
pub async fn import_marker(pool: &Pool) -> UsecaseResult<Option<String>> {
    let client = pool.get().await.map_err(db::map_err)?;
    let row = client
        .query_opt(
            "SELECT value FROM db_meta WHERE key = $1",
            &[&IMPORT_MARKER_KEY],
        )
        .await
        .map_err(db::map_err)?;
    Ok(row.map(|r| r.get::<_, String>(0)))
}

async fn docs_count(pool: &Pool) -> UsecaseResult<i64> {
    let client = pool.get().await.map_err(db::map_err)?;
    let row = client
        .query_one("SELECT count(*) FROM wiki_docs", &[])
        .await
        .map_err(db::map_err)?;
    Ok(row.get(0))
}

/// Состояние корпуса на буте относительно метки импорта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootWikiState {
    /// Метка есть: импорт выполнен ранее, корпус живёт в БД.
    Imported(String),
    /// Метки нет и таблица пуста: импорт ещё не был.
    Empty,
    /// Метки нет, но таблица непуста: данные залиты руками или импорт
    /// оборвался до метки — перезаписывать нельзя, громкий отказ.
    UnmarkedNonEmpty(i64),
}

pub async fn boot_state(pool: &Pool) -> UsecaseResult<BootWikiState> {
    if let Some(sha) = import_marker(pool).await? {
        return Ok(BootWikiState::Imported(sha));
    }
    let n = docs_count(pool).await?;
    if n == 0 {
        Ok(BootWikiState::Empty)
    } else {
        Ok(BootWikiState::UnmarkedNonEmpty(n))
    }
}

/// Импорт при необходимости: метка есть — пропуск; метки нет и флаг
/// бута не стоит — громкий отказ «вики не импортирована»; флаг стоит и
/// таблица непуста без метки — громкий отказ. Импорт идёт под тем же
/// advisory lock, что миграции.
pub async fn ensure_imported(
    pool: &Pool,
    repo: &str,
    branch: &str,
    token: &str,
    bootstrap_flag: bool,
) -> UsecaseResult<()> {
    let client = pool.get().await.map_err(db::map_err)?;
    let lock_secs = uwuwu_usecase::runtime_values::db_lock_timeout_secs();
    client
        .simple_query(&format!(
            "SET lock_timeout = '{lock_s}s'; SELECT pg_advisory_lock({})",
            db::BOOT_LOCK_KEY,
            lock_s = lock_secs
        ))
        .await
        .map_err(db::map_err)?;
    let result = ensure_locked(pool, repo, branch, token, bootstrap_flag).await;
    let _ = client
        .simple_query(&format!("SELECT pg_advisory_unlock({})", db::BOOT_LOCK_KEY))
        .await;
    result
}

async fn ensure_locked(
    pool: &Pool,
    repo: &str,
    branch: &str,
    token: &str,
    bootstrap_flag: bool,
) -> UsecaseResult<()> {
    match boot_state(pool).await? {
        BootWikiState::Imported(sha) => {
            tracing::info!(
                event = "wiki.bootstrap.skip",
                sha = %sha,
                "Wiki already imported — marker present"
            );
            Ok(())
        }
        BootWikiState::UnmarkedNonEmpty(n) => Err(db::err(format!(
            "wiki_docs непуста ({n} строк), но метки импорта нет: данные не перезаписываются; разберитесь вручную (метка не ставится автоматически)"
        ))),
        BootWikiState::Empty => {
            if !bootstrap_flag {
                return Err(db::err(
                    "wiki не импортирована: нет метки db_meta.wiki_import_sha и не выставлен UWUWU_WIKI_BOOTSTRAP=1".into(),
                ));
            }
            run_import(pool, repo, branch, token).await
        }
    }
}

/// Полный импорт архива в пустую (по контракту вызывающего) БД:
/// одна транзакция, сверка содержимого каждого дока контрольным
/// чтением внутри той же транзакции, затем метка и счётчики.
pub async fn run_import(pool: &Pool, repo: &str, branch: &str, token: &str) -> UsecaseResult<()> {
    let started = Instant::now();
    tracing::info!(
        event = "wiki.bootstrap.start",
        repo,
        branch,
        "Wiki import started"
    );
    let http = archive_http();
    let (sha, docs) = super::archive::fetch_snapshot(&http, token, repo, branch).await?;
    import_docs(pool, &sha, &docs, started).await
}

/// Тело импорта по готовому снимку архива (sha + доки): отдельная точка
/// для тестов — фикстура архива без сети.
pub async fn import_docs(
    pool: &Pool,
    sha: &str,
    docs: &[uwuwu_usecase::BulkDoc],
    started: Instant,
) -> UsecaseResult<()> {
    let total_bytes: usize = docs.iter().map(|d| d.content.len()).sum();
    // Батчи вместо стейтмент-на-док: на буте каждый round-trip дорог,
    // а импорт обязан уложиться в healthcheck-бюджет деплоя.
    const BATCH: usize = 200;
    let hashed: Vec<(&str, &str, String)> = docs
        .iter()
        .map(|d| {
            (
                d.slug.as_str(),
                d.content.as_str(),
                db::doc_hash(&d.content),
            )
        })
        .collect();
    let mut client = pool.get().await.map_err(db::map_err)?;
    let tx = client.transaction().await.map_err(db::map_err)?;
    db::set_local_timeouts(&tx).await?;
    for batch in hashed.chunks(BATCH) {
        let mut sql = String::from("INSERT INTO wiki_docs (slug, content, doc_hash) VALUES ");
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            Vec::with_capacity(batch.len() * 3);
        for (i, (slug, content, hash)) in batch.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let base = i * 3;
            sql.push_str(&format!("(${},${},${})", base + 1, base + 2, base + 3));
            params.push(slug);
            params.push(content);
            params.push(hash);
        }
        sql.push_str(
            " ON CONFLICT (slug) DO UPDATE SET content = EXCLUDED.content, \
             doc_hash = EXCLUDED.doc_hash, updated_at = now()",
        );
        tx.execute(sql.as_str(), &params[..])
            .await
            .map_err(db::map_err)?;
    }
    // Ревизии import — той же пачкой сообщений.
    let created_ms = db::now_ms();
    for batch in hashed.chunks(BATCH) {
        let mut sql = String::from(
            "INSERT INTO wiki_doc_revisions (rev, slug, op, rev_before, rev_after, content, message, created_at) VALUES ",
        );
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            Vec::with_capacity(batch.len() * 5);
        let mut revs: Vec<String> = Vec::with_capacity(batch.len());
        for (slug, _content, hash) in batch {
            revs.push(db::revision_rev(
                slug,
                "import",
                created_ms,
                None,
                Some(hash),
            ));
        }
        for (i, ((slug, content, hash), rev)) in batch.iter().zip(revs.iter()).enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let base = i * 5;
            sql.push_str(&format!(
                "(${},${},'import',NULL,${},${},'one-shot import from hub archive (uwuwu#2216)',to_timestamp(${}::bigint::double precision / 1000.0))",
                base + 1,
                base + 2,
                base + 3,
                base + 4,
                base + 5
            ));
            params.push(rev);
            params.push(slug);
            params.push(hash);
            params.push(content);
            params.push(&created_ms);
        }
        tx.execute(sql.as_str(), &params[..])
            .await
            .map_err(db::map_err)?;
    }
    // Контрольная сверка в той же транзакции: число строк и хэш каждого
    // дока против архива (состав сверяется по slug -> doc_hash).
    let rows = tx
        .query("SELECT slug, doc_hash FROM wiki_docs", &[])
        .await
        .map_err(db::map_err)?;
    if rows.len() != docs.len() {
        return Err(db::err(format!(
            "import verify: count {} != archive {} — импорт откачен целиком",
            rows.len(),
            docs.len()
        )));
    }
    let stored: std::collections::HashMap<String, String> = rows
        .iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
        .collect();
    for (slug, _content, hash) in &hashed {
        match stored.get(*slug) {
            Some(stored_hash) if stored_hash == hash => {}
            other => {
                return Err(db::err(format!(
                    "import verify: hash mismatch for «{slug}» (stored {other:?}) — импорт откачен целиком"
                )));
            }
        }
    }
    tx.execute(
        "INSERT INTO db_meta (key, value) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        &[&IMPORT_MARKER_KEY, &sha],
    )
    .await
    .map_err(db::map_err)?;
    tx.execute(
        "INSERT INTO db_meta (key, value) VALUES ('wiki_import_docs', $1) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        &[&docs.len().to_string()],
    )
    .await
    .map_err(db::map_err)?;
    tx.commit().await.map_err(db::map_err)?;

    tracing::info!(
        event = "wiki.bootstrap.done",
        sha = %sha,
        docs = docs.len(),
        bytes = total_bytes,
        ms = started.elapsed().as_millis() as u64,
        "Wiki import done"
    );
    Ok(())
}

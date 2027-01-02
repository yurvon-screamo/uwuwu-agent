//! Состояние PG-индекса поиска (uwuwu#3297): покрытие прогрева и числа
//! индекса для события semantic.index_state. Вынесено из pg_backend.rs
//! (лимит размера файла): SQL и чтения каталога, состояния на бэкенде нет.

use super::pg_backend::PgSemanticBackend;
use crate::db;
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// Непокрытые вики-доки одним запросом (uwuwu#3297): `wiki_docs` против
/// `search_meta` без передачи слугов в процесс и без сортировки корпуса.
/// NOT IN читает heap обеих маленьких таблиц (338 буферов на боевом замере);
/// NOT EXISTS уходил в merge join с index-only scan всего PK search_meta
/// (1381 буфер), прежний unnest — в 5326 буферов. slug — PK, NULL не несёт.
/// Seq scan по wiki_docs допустим: узкие строки heap, content в TOAST.
pub const UNCOVERED_SQL: &str =
    "SELECT count(*) FROM wiki_docs w WHERE w.slug NOT IN (SELECT slug FROM search_meta)";

/// Оценка планировщика числа чанков: чтение каталога вместо `count(*)`,
/// который без visibility map читал весь heap search_chunks на каждом тике.
const CHUNKS_EST_SQL: &str =
    "SELECT reltuples::bigint FROM pg_class WHERE oid = 'search_chunks'::regclass";

/// Числа индекса для события semantic.index_state. `chunks_est` — оценка
/// планировщика (None, пока статистики нет: reltuples = -1), не точное
/// число; docs и comments — точные (search_meta маленькая).
#[derive(Debug, Default)]
pub(super) struct IndexState {
    pub docs: Option<i64>,
    pub chunks_est: Option<i64>,
    pub comments: Option<i64>,
}

impl PgSemanticBackend {
    /// Покрытие индекса: всякий слаг вики присутствует в search_meta.
    /// Синк идёт посменно (транзакция на док, бюджет тика), поэтому
    /// «не пуст» — ещё не «прогрет»: частичная выдача как полная —
    /// ложь холодного окна (план §11 п. 7). corpus вики — таблица
    /// wiki_docs (PostgresWiki на том же пуле).
    pub(super) async fn uncovered_docs(&self) -> UsecaseResult<i64> {
        let client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_one(UNCOVERED_SQL, &[])
            .await
            .map_err(db::map_err)?;
        Ok(row.get(0))
    }

    /// Запомнить последнюю ошибку синка слага (uwuwu#3185): отказ поиска
    /// в холодное окно называет слаг и причину, а не только счётчик.
    pub(super) fn record_sync_failure(&self, slug: &str, error: &uwuwu_usecase::UsecaseError) {
        let reason: String = error.to_string().chars().take(200).collect();
        self.sync_failures
            .lock()
            .expect("sync failures lock")
            .insert(slug.to_string(), reason);
    }

    pub(super) fn clear_sync_failure(&self, slug: &str) {
        self.sync_failures
            .lock()
            .expect("sync failures lock")
            .remove(slug);
    }

    fn sync_failure_reason(&self, slug: &str) -> Option<String> {
        self.sync_failures
            .lock()
            .expect("sync failures lock")
            .get(slug)
            .cloned()
    }

    /// Текст холодного отказа (uwuwu#3185): счётчик плюс слаги начисто —
    /// вызывающий видит, какой документ держит поиск закрытым и почему
    /// его последний синк упал; без записанной ошибки — честно «ещё не
    /// пробовали» вместо выдуманной причины.
    pub(super) async fn ensure_warm(&self) -> UsecaseResult<()> {
        let uncovered = self.uncovered_docs().await?;
        if uncovered > 0 {
            let slugs = self.uncovered_slugs().await;
            let named: Vec<String> = slugs
                .iter()
                .map(|slug| match self.sync_failure_reason(slug) {
                    Some(reason) => format!("{slug} (last sync error: {reason})"),
                    None => slug.clone(),
                })
                .collect();
            return Err(UsecaseError::State(warmup_refusal_text(uncovered, &named)));
        }
        Ok(())
    }

    async fn uncovered_slugs(&self) -> Vec<String> {
        let client = match crate::db::checkout(&self.pool, "search.pg_backend").await {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        client
            .query(
                "SELECT slug FROM wiki_docs w                  WHERE w.slug NOT IN (SELECT slug FROM search_meta)                  ORDER BY slug LIMIT 8",
                &[],
            )
            .await
            .map(|rows| rows.iter().map(|r| r.get::<_, String>(0)).collect())
            .unwrap_or_default()
    }

    /// Числа индекса из SQL для события semantic.index_state;
    /// comments — прогресс бэкфилла комментариев (uwuwu#2367).
    pub(super) async fn index_state(&self) -> IndexState {
        let client = match crate::db::checkout(&self.pool, "search.pg_backend").await {
            Ok(c) => c,
            Err(_) => return IndexState::default(),
        };
        async fn count(client: &deadpool_postgres::Client, sql: &'static str) -> Option<i64> {
            client
                .query_one(sql, &[])
                .await
                .ok()
                .and_then(|r| r.try_get::<_, i64>(0).ok())
        }
        let docs = count(&client, "SELECT count(*) FROM search_meta").await;
        let chunks_est = count(&client, CHUNKS_EST_SQL).await.filter(|n| *n >= 0);
        let comments = count(
            &client,
            "SELECT count(*) FROM search_meta WHERE slug ~ '^task-[0-9]+-c[0-9]+$'",
        )
        .await;
        IndexState {
            docs,
            chunks_est,
            comments,
        }
    }
}

/// Текст отказа холодного окна: прежний префикс (пины UC-04) плюс поименованные
/// слаги; хвост счётчика — когда слагов больше показанного лимита.
pub(super) fn warmup_refusal_text(uncovered: i64, named: &[String]) -> String {
    let head = format!(
        "index is not built: search index warmup in progress ({uncovered} wiki docs not yet indexed)"
    );
    if named.is_empty() {
        return head;
    }
    let shown = named.len() as i64;
    let tail = if uncovered > shown {
        format!("; … and {} more", uncovered - shown)
    } else {
        String::new()
    };
    format!("{head}: {}{tail}", named.join("; "))
}

#[cfg(test)]
mod tests {
    use super::warmup_refusal_text;

    #[test]
    fn warmup_text_names_slugs_and_reasons_3185() {
        let text = warmup_refusal_text(
            1,
            &[
                "person/README (last sync error: canceling statement due to statement timeout)"
                    .to_string(),
            ],
        );
        assert!(text.contains("index is not built"), "{text}");
        assert!(
            text.contains("warmup in progress (1 wiki docs not yet indexed)"),
            "{text}"
        );
        assert!(text.contains("person/README"), "{text}");
        assert!(text.contains("statement timeout"), "{text}");
        let more = warmup_refusal_text(12, &vec!["a".to_string(); 8]);
        assert!(more.contains("… and 4 more"), "{more}");
        assert_eq!(
            warmup_refusal_text(3, &[]),
            "index is not built: search index warmup in progress (3 wiki docs not yet indexed)"
        );
    }
}

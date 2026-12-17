//! SemanticBackend на PostgreSQL/pgvector (uwuwu#2216): чанки и векторы
//! в search_chunks (HNSW cosine) + tsvector GIN, инкремент — doc_hash в
//! search_meta. Полнотекст — один AND-запрос plainto_tsquery; семантика —
//! ANN с ef_search от top × query_overfetch_factor и свёрткой по slug.
//! Гард размерности: аннотация колонки ≠ [search] embed_dims — громкий
//! отказ открытия, не тихий снос индекса.

use super::semantic::{chunk_text, search_dims, Embedder};
use crate::db;
use async_trait::async_trait;
use deadpool_postgres::Pool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use uwuwu_usecase::{SemanticBackend, UsecaseResult, WikiRepo};

pub struct PgSemanticBackend {
    pool: Pool,
    wiki: Arc<dyn WikiRepo>,
    issues: Option<Arc<dyn uwuwu_usecase::IssueIndexSource>>,
    embeddings: Arc<dyn Embedder>,
    // Прибор NFT-2a: события search.timing эмитит каждый метод о своей
    // части (fulltext — fulltext_ms; search — embed_ms и vector_ms);
    // сумма частей по двум событиям одного запроса — правило замера,
    // записанное в Деплойменте. Общего состояния на бэкенде нет.
}

enum DocSyncOutcome {
    Reindexed,
    Unchanged,
}

/// Предохранители прохода синка (uwuwu#2773, UC-1): подряд идущие
/// неудачи единиц и суммарные неудачи за проход. Сбрасывает подряд
/// только Reindexed; Unchanged нейтрален (не сбрасывает, не неудача).
const MAX_CONSECUTIVE_FAILURES: usize = 3;
const MAX_TOTAL_FAILURES: usize = 8;

#[derive(Default)]
struct SyncGuard {
    consecutive_failed: usize,
    failed: usize,
}

impl SyncGuard {
    /// Потрачено попыток бюджета: changed (успехи, включая prune сверх
    /// бюджета как прежде) плюс неудавшиеся попытки этого прохода.
    fn spent(&self, changed: usize) -> usize {
        changed + self.failed
    }

    fn on_reindexed(&mut self) {
        self.consecutive_failed = 0;
    }

    /// Неудача одной единицы: warn `semantic.doc_failed` со слагом,
    /// счётчики, Err при срабатывании любого предохранителя. Текст Err
    /// называет последнюю ошибку и какой предохранитель сработал.
    fn on_failed(&mut self, slug: &str, error: &uwuwu_usecase::UsecaseError) -> UsecaseResult<()> {
        tracing::warn!(
            event = "semantic.doc_failed",
            slug,
            error = %error,
            "doc sync failed; will retry on the next pass"
        );
        self.failed += 1;
        self.consecutive_failed += 1;
        // Предохранитель — не ошибка PG: State напрямую, без префикса db
        // (иначе триаж в semantic.backoff уходит в сторону базы).
        if self.consecutive_failed >= MAX_CONSECUTIVE_FAILURES {
            return Err(uwuwu_usecase::UsecaseError::State(format!(
                "semantic sync: предохранитель подряд сработал после {} \
                 неудач подряд (всего неудач за проход: {}); \
                 последняя ошибка слага {slug}: {error}",
                self.consecutive_failed, self.failed
            )));
        }
        if self.failed >= MAX_TOTAL_FAILURES {
            return Err(uwuwu_usecase::UsecaseError::State(format!(
                "semantic sync: суммарный предохранитель сработал после {} \
                 неудач за проход; последняя ошибка слага {slug}: {error}",
                self.failed
            )));
        }
        Ok(())
    }
}

impl PgSemanticBackend {
    pub async fn open(
        pool: Pool,
        wiki: Arc<dyn WikiRepo>,
        issues: Option<Arc<dyn uwuwu_usecase::IssueIndexSource>>,
        embeddings: Arc<dyn Embedder>,
    ) -> UsecaseResult<Self> {
        let backend = Self {
            pool,
            wiki,
            issues,
            embeddings,
        };
        backend.ensure_dims().await?;
        Ok(backend)
    }

    /// Гард размерности: фактическая аннотация колонки embedding против
    /// [search] embed_dims. Расхождение — отказ с именем, не переиндексация.
    async fn ensure_dims(&self) -> UsecaseResult<()> {
        let client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT format_type(a.atttypid, a.atttypmod) \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 WHERE c.relname = 'search_chunks' AND a.attname = 'embedding'",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(db::err(
                "search_chunks.embedding не найден: схема не применена (миграции V2)".into(),
            ));
        };
        let declared: String = row.get(0);
        let want = format!("halfvec({})", search_dims());
        if declared != want {
            return Err(db::err(format!(
                "размерность вектора расходится: колонка {declared}, конфиг embed_dims={} ({want}) — смена модели эмбеддинга требует миграции",
                search_dims()
            )));
        }
        Ok(())
    }

    async fn known_hashes(&self) -> UsecaseResult<HashMap<String, String>> {
        let client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query("SELECT slug, doc_hash FROM search_meta", &[])
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
            .collect())
    }

    /// Переиндексация одного слаги в одной транзакции: чанки, векторы, мета.
    /// Дедуп (#2612): чанк с неизменным текстом не переписывается и не
    /// переэмбеддивается — эмбеддинг платится только за новые/изменившиеся
    /// тексты, кортежи неизменных остаются на месте (иначе каждый тик с
    /// правкой одного абзаца переплачивал DELETE+INSERT всех чанков дока
    /// и повторный эмбеддинг каждого через Ollama).
    async fn reindex(&self, slug: &str, texts: Vec<String>, hash: &str) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let existing_rows = client
            .query(
                "SELECT idx, text FROM search_chunks WHERE slug = $1",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        let existing: HashMap<i32, String> = existing_rows
            .iter()
            .map(|r| (r.get::<_, i32>(0), r.get::<_, String>(1)))
            .collect();
        // Позиции, которые надо (пере)эмбеддить и переписать: индекса нет
        // в хранилище либо текст на той же позиции другой.
        let changed: Vec<usize> = texts
            .iter()
            .enumerate()
            .filter(|(idx, text)| existing.get(&(*idx as i32)) != Some(*text))
            .map(|(idx, _)| idx)
            .collect();
        let vectors: Vec<Vec<f32>> = if changed.is_empty() {
            Vec::new()
        } else {
            let docs: Vec<(String, String)> = changed
                .iter()
                .map(|&idx| (slug.to_string(), texts[idx].clone()))
                .collect();
            self.embeddings.embed_docs(&docs).await?
        };
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        // Устаревшие позиции: изменившиеся перезапишутся INSERT ниже
        // (конфликт PK), хвостовые за концом нового набора сносятся.
        let stale: Vec<i32> = existing
            .keys()
            .filter(|idx| **idx >= texts.len() as i32)
            .copied()
            .collect();
        if !stale.is_empty() {
            tx.execute(
                "DELETE FROM search_chunks WHERE slug = $1 AND idx = ANY($2)",
                &[&slug, &stale],
            )
            .await
            .map_err(db::map_err)?;
        }
        for (pos, &idx) in changed.iter().enumerate() {
            if existing.contains_key(&(idx as i32)) {
                tx.execute(
                    "DELETE FROM search_chunks WHERE slug = $1 AND idx = $2",
                    &[&slug, &(idx as i32)],
                )
                .await
                .map_err(db::map_err)?;
            }
            let literal = format!(
                "[{}]",
                vectors[pos]
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            );
            tx.execute(
                "INSERT INTO search_chunks (slug, idx, text, embedding) VALUES ($1, $2, $3, $4::text::halfvec)",
                &[&slug, &(idx as i32), &texts[idx].as_str(), &literal.as_str()],
            )
            .await
            .map_err(db::map_err)?;
        }
        tx.execute(
            "INSERT INTO search_meta (slug, doc_hash) VALUES ($1, $2) \
             ON CONFLICT (slug) DO UPDATE SET doc_hash = EXCLUDED.doc_hash",
            &[&slug, &hash],
        )
        .await
        .map_err(db::map_err)?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn sync_wiki_doc(
        &self,
        slug: &str,
        known: &HashMap<String, String>,
    ) -> UsecaseResult<DocSyncOutcome> {
        let Some(md) = self.wiki.read_doc(slug).await? else {
            return Ok(DocSyncOutcome::Unchanged);
        };
        let hash = db::doc_hash(&md);
        if known.get(slug).map(String::as_str) == Some(hash.as_str()) {
            return Ok(DocSyncOutcome::Unchanged);
        }
        let texts = chunk_text(&md);
        self.reindex(slug, texts, &hash).await?;
        Ok(DocSyncOutcome::Reindexed)
    }

    async fn sync_issue_digest(
        &self,
        digest: &uwuwu_usecase::IssueDigest,
        known: &HashMap<String, String>,
    ) -> UsecaseResult<DocSyncOutcome> {
        let slug = format!("task-{}", digest.number);
        let text = format!(
            "#{} {}\n\n{}",
            digest.number,
            digest.title,
            digest
                .body
                .chars()
                .take(uwuwu_usecase::runtime_values::digest_chars())
                .collect::<String>()
        );
        let hash = db::doc_hash(&text);
        if known.get(&slug).map(String::as_str) == Some(hash.as_str()) {
            return Ok(DocSyncOutcome::Unchanged);
        }
        let texts = chunk_text(&text);
        self.reindex(&slug, texts, &hash).await?;
        Ok(DocSyncOutcome::Reindexed)
    }

    /// Вычистка удалённых доков: слаги search_meta, которых больше нет
    /// в вики, удаляются из индекса (чанки и мета). Дайджесты задач
    /// (task-<номер>) и комментарии (task-<номер>-c<id>, uwuwu#2367)
    /// щадятся: их слагов в вики нет по построению.
    async fn prune_deleted(
        &self,
        wiki_slugs: &std::collections::HashSet<String>,
    ) -> UsecaseResult<usize> {
        let known = self.known_hashes().await?;
        let stale: Vec<String> = known
            .keys()
            .filter(|slug| !wiki_slugs.contains(*slug) && !is_task_index_slug(slug))
            .cloned()
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let mut client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        tx.execute("DELETE FROM search_chunks WHERE slug = ANY($1)", &[&stale])
            .await
            .map_err(db::map_err)?;
        tx.execute("DELETE FROM search_meta WHERE slug = ANY($1)", &[&stale])
            .await
            .map_err(db::map_err)?;
        tx.commit().await.map_err(db::map_err)?;
        tracing::info!(
            event = "semantic.prune",
            docs = stale.len(),
            "deleted docs pruned from search index"
        );
        Ok(stale.len())
    }

    async fn sync_issue_comment(
        &self,
        comment: &uwuwu_usecase::IssueCommentDigest,
        known: &HashMap<String, String>,
    ) -> UsecaseResult<DocSyncOutcome> {
        let slug = comment_slug(comment.number, comment.comment_id);
        let text = comment_text(comment);
        let hash = db::doc_hash(&text);
        if known.get(&slug).map(String::as_str) == Some(hash.as_str()) {
            return Ok(DocSyncOutcome::Unchanged);
        }
        let texts = chunk_text(&text);
        self.reindex(&slug, texts, &hash).await?;
        Ok(DocSyncOutcome::Reindexed)
    }

    /// Комментарии задач в тот же бюджет тика (uwuwu#2367): остаток
    /// бюджета — limit источника, гард по spent зеркалит sync_issues
    /// (prune мог нарастить changed сверх бюджета; неудавшиеся попытки
    /// прохода потребляют бюджет по попыткам, uwuwu#2773), limit
    /// считается saturating-вычитанием — андерфлоу невозможен.
    async fn sync_comments(
        &self,
        budget: usize,
        changed: usize,
        known: &HashMap<String, String>,
        guard: &mut SyncGuard,
    ) -> UsecaseResult<usize> {
        let Some(issues) = &self.issues else {
            return Ok(changed);
        };
        let limit = budget.saturating_sub(guard.spent(changed));
        if limit == 0 {
            return Ok(changed);
        }
        let mut changed = changed;
        for comment in issues.pending_issue_comments(limit).await? {
            if guard.spent(changed) >= budget {
                break;
            }
            let slug = comment_slug(comment.number, comment.comment_id);
            match self.sync_issue_comment(&comment, known).await {
                Ok(DocSyncOutcome::Reindexed) => {
                    changed += 1;
                    guard.on_reindexed();
                }
                Ok(DocSyncOutcome::Unchanged) => {}
                Err(e) => guard.on_failed(&slug, &e)?,
            }
        }
        Ok(changed)
    }

    async fn sync_issues(
        &self,
        budget: usize,
        changed: usize,
        known: &HashMap<String, String>,
        guard: &mut SyncGuard,
    ) -> UsecaseResult<usize> {
        let Some(issues) = &self.issues else {
            return Ok(changed);
        };
        let mut changed = changed;
        for digest in issues
            .recent_issues(uwuwu_usecase::runtime_values::recent_issues_cap())
            .await?
        {
            if guard.spent(changed) >= budget {
                break;
            }
            let slug = format!("task-{}", digest.number);
            match self.sync_issue_digest(&digest, known).await {
                Ok(DocSyncOutcome::Reindexed) => {
                    changed += 1;
                    guard.on_reindexed();
                }
                Ok(DocSyncOutcome::Unchanged) => {}
                Err(e) => guard.on_failed(&slug, &e)?,
            }
        }
        Ok(changed)
    }

    /// Числа индекса из SQL для события semantic.index_state;
    /// comments — прогресс бэкфилла комментариев (uwuwu#2367).
    async fn index_state(&self) -> (Option<i64>, Option<i64>, Option<i64>) {
        let client = match crate::db::checkout(&self.pool, "search.pg_backend").await {
            Ok(c) => c,
            Err(_) => return (None, None, None),
        };
        let docs = client
            .query_one("SELECT count(*) FROM search_meta", &[])
            .await
            .ok()
            .map(|r| r.get::<_, i64>(0));
        let chunks = client
            .query_one("SELECT count(*) FROM search_chunks", &[])
            .await
            .ok()
            .map(|r| r.get::<_, i64>(0));
        let comments = client
            .query_one(
                "SELECT count(*) FROM search_meta WHERE slug ~ '^task-[0-9]+-c[0-9]+$'",
                &[],
            )
            .await
            .ok()
            .map(|r| r.get::<_, i64>(0));
        (docs, chunks, comments)
    }
}

impl PgSemanticBackend {
    /// Покрытие индекса: всякий слаг вики присутствует в search_meta.
    /// Синк идёт посменно (транзакция на док, бюджет тика), поэтому
    /// «не пуст» — ещё не «прогрет»: частичная выдача как полная —
    /// ложь холодного окна (план §11 п. 7). Состав берётся из WikiRepo
    /// бэкенда (в проде — PostgresWiki на том же пуле).
    async fn uncovered_docs(&self) -> UsecaseResult<i64> {
        let shas = self.wiki.doc_shas().await?;
        if shas.is_empty() {
            return Ok(0);
        }
        let slugs: Vec<String> = shas.into_iter().map(|(slug, _)| slug).collect();
        let client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_one(
                "SELECT count(*) FROM unnest($1::text[]) AS s(slug) \
                 WHERE NOT EXISTS (SELECT 1 FROM search_meta m WHERE m.slug = s.slug)",
                &[&slugs],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.get(0))
    }

    async fn ensure_warm(&self) -> UsecaseResult<()> {
        let uncovered = self.uncovered_docs().await?;
        if uncovered > 0 {
            return Err(uwuwu_usecase::UsecaseError::State(format!(
                "index is not built: search index warmup in progress ({uncovered} wiki docs not yet indexed)"
            )));
        }
        Ok(())
    }
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Слаг задачи в индексе: дайджест task-<номер> или комментарий
/// task-<номер>-c<id> (uwuwu#2367). Формы task-, task-1-c, task-1-x1
/// не щадятся prune-проходом.
fn is_task_index_slug(slug: &str) -> bool {
    let Some(rest) = slug.strip_prefix("task-") else {
        return false;
    };
    match rest.split_once("-c") {
        None => all_digits(rest),
        Some((number, comment_id)) => all_digits(number) && all_digits(comment_id),
    }
}

/// Слаг комментария: пара (номер задачи, id комментария) уникальна
/// по построению (tasks.number — PK, task_comments.id — bigserial).
fn comment_slug(number: u64, comment_id: i64) -> String {
    format!("task-{number}-c{comment_id}")
}

/// Текст комментария для индекса (uwuwu#2367): шапка «номер ·
/// комментарий id · actor_kind[/actor_ref] · день в UTC», пустая
/// строка, тело обрезано до [search] comment_chars скаляров (#2612:
/// комментарии — 59% чанков индекса; тело целиком индексировалось без
/// лимита). Шапка — только в начале текста, дальше её несёт chunk_text
/// (паритет с заголовком дайджеста).
fn comment_text(comment: &uwuwu_usecase::IssueCommentDigest) -> String {
    let author = match comment.actor_ref.as_deref() {
        Some(r) if !r.is_empty() => format!("{}/{}", comment.actor_kind, r),
        _ => comment.actor_kind.clone(),
    };
    let body: String = comment
        .body
        .chars()
        .take(uwuwu_usecase::runtime_values::comment_chars())
        .collect();
    format!(
        "#{} · комментарий {} · {} · {}\n\n{}",
        comment.number, comment.comment_id, author, comment.created_day, body
    )
}

#[async_trait]
impl SemanticBackend for PgSemanticBackend {
    async fn search(&self, query: &str, top: usize) -> UsecaseResult<Vec<(f32, String)>> {
        self.ensure_warm().await?;
        let started = Instant::now();
        let qv = self.embeddings.embed_query(query).await?;
        let embed_ms = started.elapsed().as_millis() as u64;
        let literal = format!(
            "[{}]",
            qv.iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let overfetch = uwuwu_usecase::runtime_values::query_overfetch_factor().max(1);
        let inner_limit = top.saturating_mul(overfetch) as i64;
        let ef = inner_limit.clamp(40, 1000);
        if inner_limit > 1000 {
            tracing::warn!(
                event = "search.top_over_ef",
                top,
                "top × overfetch выше потолка ef_search=1000 — выдача усечена ANN"
            );
        }
        let mut client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        // iterative_scan (#2612): relaxed_order досканирует граф мимо
        // мёртвых элементов между уборками autovacuum — замена прежнего
        // синхронного VACUUM после синка.
        tx.batch_execute(&format!(
            "SET LOCAL hnsw.ef_search = {ef}; SET LOCAL hnsw.iterative_scan = 'relaxed_order'"
        ))
        .await
        .map_err(db::map_err)?;
        let rows = tx
            .query(
                "SELECT slug, max(sim) AS sim FROM (\
                     SELECT slug, 1 - (embedding <=> $1::text::halfvec) AS sim \
                     FROM search_chunks ORDER BY embedding <=> $1::text::halfvec LIMIT $2\
                 ) sub GROUP BY slug ORDER BY max(sim) DESC LIMIT $3",
                &[&literal.as_str(), &inner_limit, &(top as i64)],
            )
            .await
            .map_err(db::map_err)?;
        tx.commit().await.map_err(db::map_err).ok();
        let vector_ms = started.elapsed().as_millis() as u64 - embed_ms;
        tracing::info!(
            event = "search.timing",
            embed_ms,
            vector_ms,
            "search timing split (NFT-2a instrument; sum with the fulltext event of the same query)"
        );
        Ok(rows
            .iter()
            .map(|r| (r.get::<_, f64>(1) as f32, r.get::<_, String>(0)))
            .collect())
    }

    async fn fulltext(&self, tokens: &[String], top: usize) -> UsecaseResult<Vec<String>> {
        self.ensure_warm().await?;
        let started = Instant::now();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let needle = tokens.join(" ");
        let client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT slug FROM search_chunks \
                 WHERE tsv @@ plainto_tsquery('simple', $1) \
                 GROUP BY slug \
                 ORDER BY max(ts_rank_cd(tsv, plainto_tsquery('simple', $1))) DESC \
                 LIMIT $2",
                &[&needle.as_str(), &(top as i64)],
            )
            .await
            .map_err(db::map_err)?;
        tracing::info!(
            event = "search.timing",
            fulltext_ms = started.elapsed().as_millis() as u64,
            "search timing split (NFT-2a instrument; sum with the search event of the same query)"
        );
        Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
    }

    async fn sync_index(&self, budget: usize) -> UsecaseResult<usize> {
        let shas: Vec<(String, String)> = self.wiki.doc_shas().await?;
        let known = self.known_hashes().await?;
        let mut changed = 0usize;
        // Изоляция сбоя единицы (uwuwu#2773): ошибка одного дока не
        // роняет проход, а уходит в guard; фатальны только источники
        // списков выше и prune ниже.
        let mut guard = SyncGuard::default();
        for (slug, sha) in &shas {
            if guard.spent(changed) >= budget {
                break;
            }
            if known.get(slug).map(String::as_str) == Some(sha.as_str()) {
                continue;
            }
            match self.sync_wiki_doc(slug, &known).await {
                Ok(DocSyncOutcome::Reindexed) => {
                    changed += 1;
                    guard.on_reindexed();
                }
                Ok(DocSyncOutcome::Unchanged) => {}
                Err(e) => guard.on_failed(slug, &e)?,
            }
        }
        let wiki_slugs: std::collections::HashSet<String> =
            shas.iter().map(|(slug, _)| slug.clone()).collect();
        let pruned = self.prune_deleted(&wiki_slugs).await?;
        let changed = changed + pruned;
        let changed = self
            .sync_issues(budget, changed, &known, &mut guard)
            .await?;
        let changed = self
            .sync_comments(budget, changed, &known, &mut guard)
            .await?;
        let (docs, chunks, comments) = self.index_state().await;
        tracing::info!(
            event = "semantic.index_state",
            docs,
            chunks,
            comments,
            failed = guard.failed,
            dim = search_dims(),
            "PG index state"
        );
        if changed > 0 || guard.failed > 0 {
            tracing::info!(
                event = "semantic.sync",
                docs = changed,
                failed = guard.failed,
                "PG index synced"
            );
            // VACUUM с тика убран (#2612): пробы на живом pgvector 0.8.7
            // показали, что свеже вставленные кортежи HNSW-скан находит
            // без VACUUM — кроме вырожденных нулевых векторов (косинус не
            // определён, граф не связывается до ремонта ваккуумом);
            // реальный эмбеддер нулей не возвращает, а тестовая фикстура
            // нулевых векторов маскировала симптом подменой. Прежний
            // синхронный прогон на каждый тик с изменениями стоил
            // таблицей 456 MB трафика и был главным генератором WAL.
            // Уборку мёртвых кортежей делает autovacuum, вытеснение
            // живых мёртвыми элементами графа страхует
            // hnsw.iterative_scan в поиске.
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uwuwu_usecase::IssueCommentDigest;

    fn sample(actor_ref: Option<&str>) -> IssueCommentDigest {
        IssueCommentDigest {
            comment_id: 4168,
            number: 2367,
            actor_kind: "owner".to_string(),
            actor_ref: actor_ref.map(str::to_string),
            created_day: "2026-12-12".to_string(),
            body: "Решение: индексировать комментарии.".to_string(),
        }
    }

    #[test]
    fn comment_text_header_without_actor_ref() {
        assert_eq!(
            comment_text(&sample(None)),
            "#2367 · комментарий 4168 · owner · 2026-12-12\n\nРешение: индексировать комментарии."
        );
        assert_eq!(
            comment_text(&sample(Some(""))),
            "#2367 · комментарий 4168 · owner · 2026-12-12\n\nРешение: индексировать комментарии."
        );
    }

    /// Лимит тела комментария (#2612): тело режется до comment_chars
    /// скаляров, шапка и разделитель целы.
    #[test]
    fn comment_text_truncates_body_to_comment_chars() {
        let mut values = uwuwu_usecase::runtime_values::test_values();
        values.comment_chars = 5;
        let _guard = uwuwu_usecase::runtime_values::override_for_test(values);
        let mut c = sample(None);
        c.body = "0123456789".to_string();
        assert_eq!(
            comment_text(&c),
            "#2367 · комментарий 4168 · owner · 2026-12-12\n\n01234"
        );
    }

    #[test]
    fn comment_text_header_with_actor_ref() {
        assert_eq!(
            comment_text(&sample(Some("ses_x"))),
            "#2367 · комментарий 4168 · owner/ses_x · 2026-12-12\n\nРешение: индексировать комментарии."
        );
    }

    #[test]
    fn comment_slug_carries_number_and_id() {
        assert_eq!(comment_slug(2367, 4168), "task-2367-c4168");
    }

    #[test]
    fn index_slug_predicate_accepts_task_and_comment_forms() {
        assert!(is_task_index_slug("task-2367"));
        assert!(is_task_index_slug("task-2367-c4168"));
    }

    #[test]
    fn index_slug_predicate_rejects_malformed_forms() {
        for slug in [
            "task-",
            "task-1-c",
            "task-1-x1",
            "task-1-c2x",
            "task--1",
            "wiki/task-1",
        ] {
            assert!(!is_task_index_slug(slug), "{slug} не щадится prune");
        }
    }
}

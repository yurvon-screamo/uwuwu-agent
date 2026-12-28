//! Вики поверх PostgreSQL (uwuwu#2216): документы и ревизии в таблицах
//! wiki_docs / wiki_doc_revisions. Токен версии (doc_hash) — 40 hex
//! sha256 контента; blob_sha в порту остаётся именем, равенство токена —
//! единственный смысл (оптимистичная блокировка). Ошибки — прежние
//! классы (RaceRef, DocAbsentAtRef, AppendMissing), квитанции MCP не
//! меняются. Сетевых вызовов здесь нет: носитель — только SQL.

use super::append::append_to;
use crate::db;
use async_trait::async_trait;
use deadpool_postgres::Pool;
use sha2::Digest;
use uwuwu_usecase::{
    docs_insert::{apply_insert, duplicate_message, duplicate_worsening, outcome_of},
    AppendOutcome, BulkDoc, DocDeleteCommit, DocSnapshot, GrepSnapshot, IdClass, InsertOutcome,
    PostCheck, UsecaseError, UsecaseResult, WikiRepo,
};

pub struct PostgresWiki {
    pool: Pool,
}

/// Слуги и хеши корпуса без сортировки (uwuwu#3297): `ORDER BY slug
/// COLLATE "C"` шёл мимо PK-индекса (другая колляция) и сортировал весь
/// корпус на каждом прогреве поиска и каждом тике синка. Порядок —
/// какой отдал планировщик; consumer, которому нужен порядок, сортирует
/// сам.
pub const DOC_SHAS_SQL: &str = "SELECT slug, doc_hash FROM wiki_docs";

impl PostgresWiki {
    pub fn new(pool: Pool) -> Self {
        Self { pool }
    }

    async fn client(&self) -> UsecaseResult<deadpool_postgres::Object> {
        crate::db::checkout(&self.pool, "wiki.postgres_wiki")
            .await
            .map_err(db::map_err)
    }

    /// Одна строка дока (content, doc_hash) из свежего чтения.
    async fn row(&self, slug: &str) -> UsecaseResult<Option<(String, String)>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT content, doc_hash FROM wiki_docs WHERE slug = $1",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    /// Upsert дока и ревизия op в одной транзакции (вызывающий держит tx).
    #[allow(clippy::too_many_arguments)]
    async fn upsert_tx(
        tx: &deadpool_postgres::Transaction<'_>,
        slug: &str,
        content: &str,
        op: &str,
        message: &str,
        rev_before: Option<&str>,
    ) -> UsecaseResult<String> {
        let hash = db::doc_hash(content);
        tx.execute(
            "INSERT INTO wiki_docs (slug, content, doc_hash) VALUES ($1, $2, $3) \
             ON CONFLICT (slug) DO UPDATE SET content = EXCLUDED.content, \
             doc_hash = EXCLUDED.doc_hash, updated_at = now()",
            &[&slug, &content, &hash],
        )
        .await
        .map_err(db::map_err)?;
        db::insert_revision(
            tx,
            slug,
            op,
            rev_before,
            Some(&hash),
            Some(content),
            message,
        )
        .await
    }
}

#[async_trait]
impl WikiRepo for PostgresWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.row(slug).await?.map(|(content, _)| content))
    }

    async fn read_doc_with_sha(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        Ok(self
            .row(slug)
            .await?
            .map(|(content, doc_hash)| DocSnapshot {
                content,
                blob_sha: doc_hash,
            }))
    }

    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        self.read_doc_with_sha(slug).await
    }

    /// Снимок для docs_grep (#2053+#2216; фильтр в SQL #2612): корпус
    /// целиком в память не читается — игла и префикс отбирают строки в
    /// SQL, тела в процесс приходят только для доков с иглой. Отпечаток —
    /// 40 hex sha256 сортированных пар (slug, version) всего корпуса
    /// (метаданные без тел); порядок строк — COLLATE "C". Капы [github]
    /// docs_grep_docs_cap/docs_grep_text_cap_bytes держат громкий отказ
    /// при раздутом корпусе (обещание дескриптора тула): сначала агрегаты
    /// без тел (count/sum по метаданным), тела читаются только после
    /// прохождения капов. Все чтения — в одной REPEATABLE READ
    /// транзакции: снимок атомарен, как прежнее полное чтение корпуса.
    async fn grep_docs(&self, pattern: &str, prefix: &str) -> UsecaseResult<GrepSnapshot> {
        let docs_cap = uwuwu_usecase::runtime_values::docs_grep_docs_cap() as i64;
        let text_cap = uwuwu_usecase::runtime_values::docs_grep_text_cap_bytes() as i64;
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .await
            .map_err(db::map_err)?;
        let totals = tx
            .query_one(
                "SELECT count(*), coalesce(sum(octet_length(content)), 0) FROM wiki_docs",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        let total_docs: i64 = totals.get(0);
        let total_bytes: i64 = totals.get(1);
        if total_docs > docs_cap {
            return Err(UsecaseError::Board(format!(
                "wiki snapshot: docs cap {docs_cap} exceeded (corpus {total_docs} docs)"
            )));
        }
        if total_bytes > text_cap {
            return Err(UsecaseError::Board(format!(
                "wiki snapshot: text cap {text_cap} bytes exceeded (corpus {total_bytes} bytes)"
            )));
        }
        let pair_rows = tx
            .query(
                "SELECT slug, doc_hash FROM wiki_docs ORDER BY slug COLLATE \"C\"",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        let mut fingerprint_input = String::new();
        for row in &pair_rows {
            fingerprint_input.push_str(&row.get::<_, String>(0));
            fingerprint_input.push('\0');
            fingerprint_input.push_str(&row.get::<_, String>(1));
            fingerprint_input.push('\0');
        }
        let digest = sha2::Sha256::digest(fingerprint_input.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let sha = hex[..40].to_string();
        let prefix_pred = "($2 = '' OR slug = $2 OR left(slug, length($2) + 1) = $2 || '/')";
        let seen_row = tx
            .query_one(
                "SELECT count(*) FROM wiki_docs \
                 WHERE ($1 = '' OR slug = $1 OR left(slug, length($1) + 1) = $1 || '/')",
                &[&prefix],
            )
            .await
            .map_err(db::map_err)?;
        let docs_seen: i64 = seen_row.get(0);
        let rows = tx
            .query(
                &format!(
                    "SELECT slug, content FROM wiki_docs \
                     WHERE {prefix_pred} AND strpos(content, $1) > 0 \
                     ORDER BY slug COLLATE \"C\""
                ),
                &[&pattern, &prefix],
            )
            .await
            .map_err(db::map_err)?;
        let docs: Vec<BulkDoc> = rows
            .iter()
            .map(|r| BulkDoc {
                slug: r.get(0),
                content: r.get(1),
            })
            .collect();
        tx.commit().await.map_err(db::map_err)?;
        Ok(GrepSnapshot {
            sha,
            total_docs: total_docs.max(0) as usize,
            docs_seen: docs_seen.max(0) as usize,
            docs,
        })
    }

    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        let client = self.client().await?;
        let prefix = prefix.trim_matches('/');
        let rows = client
            .query(
                "SELECT slug FROM wiki_docs \
                 WHERE ($1 = '' OR slug = $1 OR left(slug, length($1) + 1) = $1 || '/') \
                 ORDER BY slug COLLATE \"C\"",
                &[&prefix],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
    }

    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        let client = self.client().await?;
        let rows = client.query(DOC_SHAS_SQL, &[]).await.map_err(db::map_err)?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    async fn write_doc(&self, slug: &str, content: &str, message: &str) -> UsecaseResult<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let before: Option<String> = tx
            .query_opt(
                "SELECT doc_hash FROM wiki_docs WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?
            .map(|r| r.get(0));
        Self::upsert_tx(&tx, slug, content, "write", message, before.as_deref()).await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        message: &str,
        expected_sha: Option<&str>,
    ) -> UsecaseResult<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let current: Option<String> = tx
            .query_opt(
                "SELECT doc_hash FROM wiki_docs WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?
            .map(|r| r.get(0));
        match (&current, expected_sha) {
            // Токен передан, строки нет — прежний честный отказ
            // (check_expected_blob, ветка Ok(None)): запись поверх
            // удалённого дока молча не воскрешает.
            (None, Some(expected)) => {
                return Err(UsecaseError::DocAbsentAtRef(format!(
                    "wiki: {slug} already absent (snapshot {expected}); no write was committed"
                )));
            }
            (Some(actual), Some(expected)) if actual != expected => {
                return Err(UsecaseError::RaceRef(format!(
                    "wiki: version changed for {slug} (read {expected}, current {actual})"
                )));
            }
            _ => {}
        }
        Self::upsert_tx(&tx, slug, content, "write", message, current.as_deref()).await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }

    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        message: &str,
        now: &str,
    ) -> UsecaseResult<AppendOutcome> {
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_opt(
                "SELECT content, doc_hash FROM wiki_docs WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(UsecaseError::AppendMissing(format!(
                "doc does not exist: {slug}"
            )));
        };
        let (content, before): (String, String) = (row.get(0), row.get(1));
        let (next, fm) = append_to(content.clone(), line, now);
        // Дифф-гард дублей #2614 (S5) внутри транзакции: отказ — до upsert.
        if let Some(d) = duplicate_worsening(&content, &next) {
            return Err(UsecaseError::DocRefused(duplicate_message(slug, &d)));
        }
        let lines = next.lines().count();
        Self::upsert_tx(&tx, slug, &next, "append", message, Some(&before)).await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(AppendOutcome { lines, fm })
    }

    /// Атомарная выдача ID (#2614, UC-1): блокировка строки дока — прямое
    /// окно между чтением и записью закрыто внутри одной транзакции.
    async fn insert_numbered_row(
        &self,
        slug: &str,
        anchor: &str,
        class: IdClass,
        row_template: &str,
        message: &str,
        now: &str,
    ) -> UsecaseResult<InsertOutcome> {
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_opt(
                "SELECT content, doc_hash FROM wiki_docs WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(UsecaseError::DocRefused(format!(
                "refused: insert-nonexistent — doc «{slug}» does not exist; \
                 create it via docs_write; nothing was written"
            )));
        };
        let (content, before): (String, String) = (row.get(0), row.get(1));
        let (next, plan, fm) = apply_insert(&content, anchor, class, row_template, now)
            .map_err(|r| UsecaseError::DocRefused(r.message(slug, &content)))?;
        let outcome = outcome_of(&content, &next, &plan, fm);
        Self::upsert_tx(&tx, slug, &next, "insert_row", message, Some(&before)).await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(outcome)
    }

    async fn delete_doc(
        &self,
        slug: &str,
        old_blob_sha: &str,
        message: &str,
    ) -> UsecaseResult<DocDeleteCommit> {
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_opt(
                "SELECT doc_hash FROM wiki_docs WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Err(UsecaseError::DocAbsentAtRef(format!(
                "wiki: {slug} already absent (snapshot {old_blob_sha}); no delete was committed, backup of the read version only"
            )));
        };
        let actual: String = row.get(0);
        if actual != old_blob_sha {
            return Err(UsecaseError::RaceRef(format!(
                "wiki: version changed for {slug} (read {old_blob_sha}, current {actual})"
            )));
        }
        tx.execute("DELETE FROM wiki_docs WHERE slug = $1", &[&slug])
            .await
            .map_err(db::map_err)?;
        let rev =
            db::insert_revision(&tx, slug, "delete", Some(&actual), None, None, message).await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(DocDeleteCommit {
            commit_sha: rev,
            post_check: PostCheck::ConfirmedAbsent,
        })
    }
}

//! Общий проверяемый путь записи вики-дока (#2414) для MCP и UI.
use crate::slug_guard::{self, SlugVerdict};
use crate::{cron_journal, fm_guard, sanitize_slug, UsecaseError, WikiRepo};
use std::sync::Arc;
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedSha {
    FromSnapshot,
    Sha(String),
    Absent,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRequest {
    pub slug: String,
    pub content: String,
    pub message: String,
    pub expected: ExpectedSha,
}
#[derive(Debug, PartialEq, Eq)]
pub struct WriteOutcome {
    pub verdict: fm_guard::FmGuard,
    pub degraded: Option<&'static str>,
    /// Хеш снимка до записи (None — дока не было) и после (uwuwu#3149):
    /// квитанция называет doc_hash before→after, вызывающий ведёт цепочку.
    pub hash_before: Option<String>,
    pub hash_after: String,
}
#[derive(Debug)]
pub enum DocsWriteError {
    EmptySlug,
    JournalRefused(String),
    RootPrefix {
        slug: String,
        candidates: Vec<String>,
    },
    ParentCollision {
        parent: String,
    },
    SuffixCollision {
        slug: String,
        candidates: Vec<String>,
    },
    ReadFailed(String),
    Conflict {
        slug: String,
        /// Текущий живой хеш на момент отказа (None — дока нет): отказ
        /// называет его вызывающему (uwuwu#3149), перечитать и повторить.
        current: Option<String>,
    },
    /// Дифф-гард дублирующихся глобальных ID (#2614, S5/NFT-1): запись
    /// отказана до носителя, счёт ID вырос и стал больше одного.
    DuplicateId {
        slug: String,
        id: String,
        before: usize,
        after: usize,
    },
    Wiki(UsecaseError),
}
pub struct DocsWriteUseCase {
    wiki: Arc<dyn WikiRepo>,
}
impl DocsWriteUseCase {
    pub fn new(wiki: Arc<dyn WikiRepo>) -> Self {
        Self { wiki }
    }
    pub async fn write(
        &self,
        request: WriteRequest,
        now: &str,
    ) -> Result<WriteOutcome, DocsWriteError> {
        let slug = sanitize_slug(&request.slug);
        if slug.is_empty() {
            return Err(DocsWriteError::EmptySlug);
        }
        cron_journal::refuse(&slug).map_err(DocsWriteError::JournalRefused)?;
        let (existing, degraded) = self.snapshot(&slug, &request.content).await?;
        // Снимок не прочитан — before неизвестен, дифф-гард ниже пропускается;
        // деградацию slug-дерева (guard_new_slug) это не отменяет: там
        // чтение удалось, и для нового дока before достоверно пуст.
        let snapshot_failed = degraded.is_some();
        // Конфликт ожидаемого состояния — до гардов и записи.
        let expected_sha = expected_sha(&slug, &existing, &request.expected)?;
        let degraded = self.guard_new_slug(&slug, &existing, degraded).await?;
        let (content, verdict) = fm_guard::guard(
            existing.as_ref().map(|doc| doc.content.as_str()),
            &request.content,
            &slug,
            now,
        );
        // Дифф-гард #2614 (S5): после fm-сборки, до записи. Пропуск — только
        // при сбое чтения снимка (before неизвестен, прежняя деградация
        // квитанции). Сбой slug-дерева гард не отключает.
        if !snapshot_failed {
            let before = existing.as_ref().map(|d| d.content.as_str()).unwrap_or("");
            if let Some(d) = crate::docs_insert::duplicate_worsening(before, &content) {
                return Err(DocsWriteError::DuplicateId {
                    slug: slug.clone(),
                    id: d.id,
                    before: d.before,
                    after: d.after,
                });
            }
        }
        let hash_before = existing.as_ref().map(|d| d.blob_sha.clone());
        let hash_after = crate::docs_ids::doc_hash40(&content);
        self.wiki
            .write_doc_checked(&slug, &content, &request.message, expected_sha.as_deref())
            .await
            .map_err(DocsWriteError::Wiki)?;
        Ok(WriteOutcome {
            verdict,
            degraded,
            hash_before,
            hash_after,
        })
    }
    /// Снимок; сбой чтения при fm-входе — деградация, без — отказ.
    async fn snapshot(
        &self,
        slug: &str,
        incoming: &str,
    ) -> Result<(Option<crate::DocSnapshot>, Option<&'static str>), DocsWriteError> {
        match self.wiki.read_doc_snapshot(slug).await {
            Ok(doc) => Ok((doc, None)),
            Err(e) => {
                if fm_guard::split(incoming).is_none() {
                    return Err(DocsWriteError::ReadFailed(format!(
                        "fm-guard needs the current doc, read «{slug}» failed: {e}"
                    )));
                }
                log_degraded("docs_write", slug, "doc read failed", &e);
                Ok((None, Some("doc read failed")))
            }
        }
    }
    /// Слаг-гард нового документа по дереву (#1613).
    async fn guard_new_slug(
        &self,
        slug: &str,
        existing: &Option<crate::DocSnapshot>,
        degraded: Option<&'static str>,
    ) -> Result<Option<&'static str>, DocsWriteError> {
        if degraded.is_some() {
            if let Some(candidates) = slug_guard::check_root(slug) {
                return Err(root_prefix(slug, candidates));
            }
            return Ok(degraded);
        }
        if existing.is_some() {
            return Ok(degraded);
        }
        let mut degraded = degraded;
        let live = match self.wiki.list_docs("").await {
            Ok(live) => live,
            Err(e) => {
                log_degraded("docs_write", slug, "tree unavailable", &e);
                degraded = Some("tree unavailable");
                Vec::new()
            }
        };
        match slug_guard::check(slug, &live) {
            SlugVerdict::RootPrefix(candidates) => Err(root_prefix(slug, candidates)),
            SlugVerdict::ParentCollision(parent) => Err(DocsWriteError::ParentCollision { parent }),
            SlugVerdict::SuffixCollision(candidates) => Err(suffix_collision(slug, candidates)),
            SlugVerdict::Clear => Ok(degraded),
        }
    }
}
/// Ожидаемый sha по режиму и снимку; конфликт — отказ.
fn expected_sha(
    slug: &str,
    existing: &Option<crate::DocSnapshot>,
    expected: &ExpectedSha,
) -> Result<Option<String>, DocsWriteError> {
    let conflict = || DocsWriteError::Conflict {
        slug: slug.to_string(),
        current: existing
            .as_ref()
            .map(|d| d.blob_sha.clone())
            .filter(|h| !h.is_empty()),
    };
    match expected {
        ExpectedSha::FromSnapshot => Ok(existing
            .as_ref()
            .and_then(|doc| (!doc.blob_sha.is_empty()).then_some(doc.blob_sha.clone()))),
        ExpectedSha::Sha(sha) => {
            let live = existing.as_ref().map(|doc| doc.blob_sha.as_str());
            if live != Some(sha.as_str()) {
                Err(conflict())
            } else {
                Ok(Some(sha.clone()))
            }
        }
        ExpectedSha::Absent => {
            if existing.is_some() {
                Err(conflict())
            } else {
                Ok(None)
            }
        }
    }
}
fn root_prefix(slug: &str, candidates: Vec<String>) -> DocsWriteError {
    DocsWriteError::RootPrefix {
        slug: slug.to_string(),
        candidates,
    }
}
fn suffix_collision(slug: &str, candidates: Vec<String>) -> DocsWriteError {
    DocsWriteError::SuffixCollision {
        slug: slug.to_string(),
        candidates,
    }
}
fn log_degraded(tool: &str, slug: &str, reason: &str, error: &impl std::fmt::Display) {
    tracing::warn!(
        event = "slug_guard.degraded",
        tool,
        slug,
        reason,
        error = %error,
        "collision checks skipped"
    );
}
#[cfg(test)]
#[path = "docs_write_tests.rs"]
mod docs_write_tests;

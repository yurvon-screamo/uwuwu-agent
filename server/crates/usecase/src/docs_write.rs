//! Общий проверяемый путь записи вики-дока (#2414): один путь для
//! MCP `docs_write` и UI-эндпоинта сохранения — гарды (журнальный
//! слаг, слаг-коллизии по живому дереву, fm-шапка, проверяемый sha)
//! существуют в единственном экземпляре. Presentation форматирует
//! отказы; квитанции MCP не меняются.

use std::sync::Arc;

use crate::slug_guard::{self, SlugVerdict};
use crate::{cron_journal, fm_guard, sanitize_slug, UsecaseError, WikiRepo};

/// Ожидаемый sha записи: MCP берёт sha живого снимка, UI — sha
/// открытого документа (или отсутствие документа при создании).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedSha {
    /// Как раньше у MCP: версия берётся из только что прочитанного снимка.
    FromSnapshot,
    /// Документ с этим blob sha обязан быть текущим, иначе конфликт.
    Sha(String),
    /// Документ обязан отсутствовать (создание), иначе конфликт.
    Absent,
}

/// Вход общего пути записи.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRequest {
    pub slug: String,
    pub content: String,
    pub message: String,
    pub expected: ExpectedSha,
}

/// Исход записи: ветка fm-гарда и деградация проверок, если была.
#[derive(Debug, PartialEq, Eq)]
pub struct WriteOutcome {
    pub verdict: fm_guard::FmGuard,
    pub degraded: Option<&'static str>,
}

/// Отказы общего пути до записи и на записи; форматирование — у
/// presentation (MCP-тексты и HTTP-статусы одни и те же ветки).
#[derive(Debug)]
pub enum DocsWriteError {
    EmptySlug,
    /// Журнальный слаг: текст отказа `cron_journal::refuse`.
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
    /// Чтение текущего дока упало, а вход без fm: веткам Carried/Created
    /// док нужен, запись рвётся громко (прежняя ветка MCP).
    ReadFailed(String),
    /// Ожидаемый sha клиента не совпал с живым снимком (или документ
    /// появился при ожидаемом отсутствии).
    Conflict {
        slug: String,
    },
    /// Отказ адаптера записи (гонка ref, недоступность дерева коммита).
    Wiki(UsecaseError),
}

pub struct DocsWriteUseCase {
    wiki: Arc<dyn WikiRepo>,
}

impl DocsWriteUseCase {
    pub fn new(wiki: Arc<dyn WikiRepo>) -> Self {
        Self { wiki }
    }

    /// Санитизация слага → пустой/журнальный отказ → снимок → гарды
    /// нового документа по живому дереву → fm-гвард → проверяемая
    /// запись. Порядок веток — прежний `docs_write` (#1444/#1613).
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
        let incoming = &request.content;
        let (existing, read_failed) = match self.wiki.read_doc_snapshot(&slug).await {
            Ok(doc) => (doc, None),
            Err(e) => {
                if fm_guard::split(incoming).is_none() {
                    return Err(DocsWriteError::ReadFailed(format!(
                        "fm-guard needs the current doc, read «{slug}» failed: {e}"
                    )));
                }
                log_degraded("docs_write", &slug, "doc read failed", &e);
                (None, Some("doc read failed"))
            }
        };
        // Конфликт ожидаемого состояния — до гардов и записи: расхождение
        // клиентского sha не лечится ни одной веткой ниже.
        let expected_sha = match &request.expected {
            ExpectedSha::FromSnapshot => existing
                .as_ref()
                .and_then(|doc| (!doc.blob_sha.is_empty()).then_some(doc.blob_sha.clone())),
            ExpectedSha::Sha(sha) => {
                let live = existing.as_ref().map(|doc| doc.blob_sha.as_str());
                if live != Some(sha.as_str()) {
                    return Err(DocsWriteError::Conflict { slug });
                }
                Some(sha.clone())
            }
            ExpectedSha::Absent => {
                if existing.is_some() {
                    return Err(DocsWriteError::Conflict { slug });
                }
                None
            }
        };
        let mut degraded = read_failed;
        if degraded.is_some() {
            if let Some(candidates) = slug_guard::check_root(&slug) {
                return Err(DocsWriteError::RootPrefix { slug, candidates });
            }
        } else if existing.is_none() {
            let live = match self.wiki.list_docs("").await {
                Ok(live) => live,
                Err(e) => {
                    log_degraded("docs_write", &slug, "tree unavailable", &e);
                    degraded = Some("tree unavailable");
                    Vec::new()
                }
            };
            match slug_guard::check(&slug, &live) {
                SlugVerdict::RootPrefix(candidates) => {
                    return Err(DocsWriteError::RootPrefix { slug, candidates });
                }
                SlugVerdict::ParentCollision(parent) => {
                    return Err(DocsWriteError::ParentCollision { parent });
                }
                SlugVerdict::SuffixCollision(candidates) => {
                    return Err(DocsWriteError::SuffixCollision { slug, candidates });
                }
                SlugVerdict::Clear => {}
            }
        }
        let (content, verdict) = fm_guard::guard(
            existing.as_ref().map(|doc| doc.content.as_str()),
            incoming,
            &slug,
            now,
        );
        self.wiki
            .write_doc_checked(&slug, &content, &request.message, expected_sha.as_deref())
            .await
            .map_err(DocsWriteError::Wiki)?;
        Ok(WriteOutcome { verdict, degraded })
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

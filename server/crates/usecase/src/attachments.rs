//! Нативные вложения задач и комментариев (#2374): байты — в том же
//! бакете через порт `BlobStore`, метаданные — в таблице `attachments`.
//! Вечный URL `/attachments/<uuid>` отдаёт сервер без подписи и без
//! TTL; загрузки — за гейтами (UI-кука, MCP-OAuth). Лимит — отдельный
//! `[blob] attachment_max_bytes` (100 МиБ по санкции владельца).

use crate::blobs::{content_type_for, BlobLimits, BlobPlace, BlobStore};
use crate::error::{UsecaseError, UsecaseResult};
use async_trait::async_trait;
use std::sync::Arc;
use uwuwu_domain::{AttachmentId, BlobKey};

pub use crate::attachment_meta::{AttachmentMeta, AttachmentState};

/// Порт носителя метаданных: прод — PostgreSQL (`board/attachments.rs`
/// сервера), тесты — память (`test_support` сервера, фейк ниже).
#[async_trait]
pub trait AttachmentRepo: Send + Sync {
    async fn insert(&self, meta: &AttachmentMeta) -> UsecaseResult<()>;
    async fn get(&self, id: &AttachmentId) -> UsecaseResult<Option<AttachmentMeta>>;
    async fn mark_ready(&self, id: &AttachmentId, size: u64, sha256: &str) -> UsecaseResult<()>;
    /// Привязка только свободных id своего проекта; любой непригодный
    /// id — отказ до записей (атомарно на уровне адаптера).
    async fn link(
        &self,
        ids: &[AttachmentId],
        task: i64,
        comment: Option<i64>,
        project: &str,
    ) -> UsecaseResult<()>;
    async fn list_for_task(&self, task: i64) -> UsecaseResult<Vec<AttachmentMeta>>;
    /// Кандидаты GC (#2484): старше порога, висячие или `pending`.
    async fn list_gc_candidates(
        &self,
        cutoff_ms: i64,
        limit: usize,
    ) -> UsecaseResult<Vec<AttachmentMeta>>;
    /// Захват кандидата под удаление (#2484): охраняемое удаление
    /// строки с повторной проверкой предиката; None — строка за это
    /// время связалась/подтвердилась (гонка проиграна, не трогаем).
    async fn claim_gc_candidate(
        &self,
        id: &AttachmentId,
        cutoff_ms: i64,
    ) -> UsecaseResult<Option<AttachmentMeta>>;
}

/// Итог прохода GC вложений (#2484): removed — захвачено строк,
/// bytes — учтённый объём их объектов, failed — сбои на элемент.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentGcReport {
    pub removed: usize,
    pub bytes: u64,
    pub failed: usize,
}

/// Квитанция готовой загрузки (data-режим и UI-upload).
#[derive(Debug, Clone)]
pub struct AttachmentReceipt {
    pub id: AttachmentId,
    pub filename: String,
    pub content_type: String,
    pub size: u64,
}

/// Квитанция резерва: presigned PUT наружу, байты ещё не залиты.
#[derive(Debug, Clone)]
pub struct AttachmentReserveReceipt {
    pub id: AttachmentId,
    pub put_url: String,
    pub put_ttl_secs: u64,
    pub filename: String,
    pub content_type: String,
}

/// Живая пара носителей usecase вложений (байты + метаданные).
pub(crate) type Parts<'a> = (&'a Arc<dyn BlobStore>, &'a Arc<dyn AttachmentRepo>);

/// Параметры свежей строки вложения (бандл вместо 9 аргументов).
pub(crate) struct FreshMeta<'a> {
    pub id: AttachmentId,
    pub key: &'a BlobKey,
    pub name: &'a str,
    pub project: &'a str,
    pub task: Option<u64>,
    pub created_by: &'a str,
    pub state: AttachmentState,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

pub struct AttachmentUseCase {
    store: Option<Arc<dyn BlobStore>>,
    repo: Option<Arc<dyn AttachmentRepo>>,
    limits: BlobLimits,
    public_base_url: String,
    missing_env: Vec<String>,
}

impl AttachmentUseCase {
    pub fn ready(
        store: Arc<dyn BlobStore>,
        repo: Arc<dyn AttachmentRepo>,
        limits: BlobLimits,
        public_base_url: String,
    ) -> Self {
        Self {
            store: Some(store),
            repo: Some(repo),
            limits,
            public_base_url,
            missing_env: Vec::new(),
        }
    }

    /// Без носителя (нет S3 env и/или доски): тулы отказывают громко
    /// с перечнем недостающего, сервер стартует (образец BlobUseCase).
    pub fn missing(env_names: Vec<String>, limits: BlobLimits, public_base_url: String) -> Self {
        Self {
            store: None,
            repo: None,
            limits,
            public_base_url,
            missing_env: env_names,
        }
    }

    pub fn attachment_max_bytes(&self) -> usize {
        self.limits.attachment_max_bytes
    }

    pub fn attachment_gc_ttl_secs(&self) -> u64 {
        self.limits.attachment_gc_ttl_secs
    }

    pub(crate) fn presign_put_ttl_secs(&self) -> u64 {
        self.limits.presign_put_ttl_secs
    }

    /// Относительный путь вечного URL (UI подставляет свой origin).
    pub fn public_path(id: &AttachmentId) -> String {
        format!("/attachments/{}", id.as_str())
    }

    /// Абсолютный вечный URL для квитанций MCP: без настроенной базы
    /// тулы отказывают с перечнем, а не отдают относительный путь,
    /// который гард и внешний читатель не примут.
    pub fn public_url(&self, id: &AttachmentId) -> UsecaseResult<String> {
        let base = self.public_base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(UsecaseError::Blob(
                "attachment URLs are not configured: set [blob] public_base_url \
                 (e.g. https://agent.uwuwu.net) — without it no eternal URL can be issued"
                    .into(),
            ));
        }
        Ok(format!("{base}{}", Self::public_path(id)))
    }

    pub(crate) fn parts(&self) -> UsecaseResult<Parts<'_>> {
        match (&self.store, &self.repo) {
            (Some(store), Some(repo)) => Ok((store, repo)),
            _ if !self.missing_env.is_empty() => Err(UsecaseError::BlobNotConfigured(format!(
                "set the variables: {}",
                self.missing_env.join(", ")
            ))),
            _ => Err(UsecaseError::Blob(
                "attachment metadata store is not configured (PostgreSQL board unavailable)".into(),
            )),
        }
    }

    pub(crate) fn new_id() -> AttachmentId {
        // Генерация — uuid-крейт слоя, домен проверяет канон v4.
        AttachmentId::parse(&uuid::Uuid::new_v4().to_string()).expect("uuid v4 passes the guard")
    }

    pub(crate) fn key_of(meta: &AttachmentMeta) -> UsecaseResult<BlobKey> {
        BlobKey::parse_read(&meta.blob_key).ok_or_else(|| {
            UsecaseError::BlobBadKey(format!(
                "stored blob key failed the guard: {}",
                meta.blob_key
            ))
        })
    }

    pub(crate) fn fresh_meta(fresh: FreshMeta<'_>) -> AttachmentMeta {
        AttachmentMeta {
            id: fresh.id,
            blob_key: fresh.key.as_str().to_string(),
            project: fresh.project.to_string(),
            task_number: fresh.task.map(|n| n as i64),
            comment_id: None,
            filename: fresh.name.to_string(),
            content_type: content_type_for(fresh.name),
            size: fresh.size,
            sha256: fresh.sha256,
            state: fresh.state,
            created_by: fresh.created_by.to_string(),
            created_ms: None,
        }
    }

    pub(crate) fn target(
        project: &str,
        task: Option<u64>,
        filename: &str,
    ) -> UsecaseResult<BlobPlace> {
        if project.trim().is_empty() {
            return Err(UsecaseError::Blob(
                "attachment project is required (key segment and link guard)".into(),
            ));
        }
        Ok(BlobPlace {
            project: project.to_string(),
            task,
            filename: filename.to_string(),
        })
    }
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
pub(crate) mod attachments_tests;

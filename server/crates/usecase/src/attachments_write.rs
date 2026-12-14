//! Запись вложений (#2374): data-режим, резерв и confirm. Вторая
//! `impl AttachmentUseCase` — размерный канон режет модули по 200 строк.

use super::attachments::{
    AttachmentMeta, AttachmentReceipt, AttachmentReserveReceipt, AttachmentUseCase, FreshMeta,
};
use crate::attachment_meta::AttachmentState;
use crate::attachments::AttachmentRepo;
use crate::blobs::{build_key, content_type_for, sha256_hex};
use crate::error::{UsecaseError, UsecaseResult};
use std::sync::Arc;
use uwuwu_domain::{AttachmentId, BlobKey};

impl AttachmentUseCase {
    /// Data-режим: кап → ключ по AttachmentId (новый объект на загрузку,
    /// без дедупа) → `put` → строка сразу `ready`.
    pub async fn place(
        &self,
        filename: &str,
        bytes: &[u8],
        project: &str,
        task: Option<u64>,
        created_by: &str,
    ) -> UsecaseResult<AttachmentReceipt> {
        let (store, repo) = self.parts()?;
        let cap = self.attachment_max_bytes();
        if bytes.len() > cap {
            return Err(UsecaseError::BlobTooBig(format!(
                "{} bytes over the {} limit ([blob] attachment_max_bytes)",
                bytes.len(),
                cap
            )));
        }
        let id = Self::new_id();
        let (key, name) = build_key(&Self::target(project, task, filename)?, id.as_str())?;
        let content_type = content_type_for(&name);
        // Строка первой (pending), затем байты, затем mark_ready: сбой
        // put оставляет 404-pending, а не объект без строки (ревью Low-4).
        let sha = sha256_hex(bytes);
        let meta = Self::fresh_meta(FreshMeta {
            id: id.clone(),
            key: &key,
            name: &name,
            project,
            task,
            created_by,
            state: AttachmentState::Pending,
            size: Some(bytes.len() as u64),
            sha256: Some(sha.clone()),
        });
        repo.insert(&meta).await?;
        store.put(&key, &content_type, bytes).await?;
        repo.mark_ready(&id, bytes.len() as u64, &sha).await?;
        Ok(AttachmentReceipt {
            id,
            filename: name,
            content_type,
            size: bytes.len() as u64,
        })
    }

    /// Резерв под presigned PUT: объявленный размер свыше капа
    /// отказывается до строки и объекта; иначе строка `pending`.
    pub async fn reserve(
        &self,
        filename: &str,
        project: &str,
        task: Option<u64>,
        size_hint: Option<u64>,
        created_by: &str,
    ) -> UsecaseResult<AttachmentReserveReceipt> {
        let (store, repo) = self.parts()?;
        let cap = self.attachment_max_bytes() as u64;
        if let Some(declared) = size_hint {
            if declared > cap {
                return Err(UsecaseError::BlobTooBig(format!(
                    "declared {} bytes over the {cap} limit ([blob] attachment_max_bytes); \
                     no reservation was made and no object was written",
                    declared
                )));
            }
        }
        let id = Self::new_id();
        let (key, name) = build_key(&Self::target(project, task, filename)?, id.as_str())?;
        let content_type = content_type_for(&name);
        let meta = Self::fresh_meta(FreshMeta {
            id: id.clone(),
            key: &key,
            name: &name,
            project,
            task,
            created_by,
            state: AttachmentState::Pending,
            size: None,
            sha256: None,
        });
        repo.insert(&meta).await?;
        Ok(AttachmentReserveReceipt {
            put_url: store.presign_put_url(&key, &content_type),
            put_ttl_secs: self.presign_put_ttl_secs(),
            id,
            filename: name,
            content_type,
        })
    }

    /// Подтверждение резерва: сначала `head` (нет объекта — громкий
    /// отказ, строка остаётся `pending`; свыше капа — объект удаляется,
    /// отказ, строка остаётся `pending` без объекта), и только объект
    /// в капе читается под sha256 и становится `ready`.
    pub async fn confirm(&self, id: &AttachmentId) -> UsecaseResult<AttachmentMeta> {
        let (store, repo) = self.parts()?;
        let meta = self.meta_inner(repo, id).await?;
        if meta.state == AttachmentState::Ready {
            return Ok(meta);
        }
        let key = Self::key_of(&meta)?;
        let cap = self.attachment_max_bytes() as u64;
        let Some(size) = store.head(&key).await? else {
            return Err(UsecaseError::Blob(format!(
                "attachment {} has no uploaded object yet: upload the bytes to the \
                 presigned PUT URL from the reserve receipt, then confirm again",
                id.as_str()
            )));
        };
        if size > cap {
            return Err(self.oversize_refusal(store, &key, id, cap, size).await?);
        }
        // Поток под sha256 — отдельным хелпером (размерный канон).
        let (total, sha) = self.hash_streamed_object(store, &key, id, cap).await?;
        repo.mark_ready(id, total, &sha).await?;
        self.meta_inner(repo, id).await
    }

    /// Инкрементный sha256 потоком (#2484): объект до капа не
    /// материализуется целиком. Все три точки oversize на потоковом
    /// пути (declared у носителя, терминальный BlobTooBig кап-обёртки
    /// посреди стрима, собственный счётчик) караются единообразно с
    /// head-oversize: объект удалён, строка pending (ревью Common-1).
    async fn hash_streamed_object(
        &self,
        store: &Arc<dyn crate::blobs::BlobStore>,
        key: &BlobKey,
        id: &AttachmentId,
        cap: u64,
    ) -> UsecaseResult<(u64, String)> {
        let mut stream = match store.open_stream(key, self.attachment_max_bytes()).await {
            Ok((_declared, s)) => s,
            Err(UsecaseError::BlobTooBig(_)) => {
                return Err(self.oversize_refusal(store, key, id, cap, cap + 1).await?);
            }
            Err(e) => return Err(e),
        };
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(UsecaseError::BlobTooBig(_)) => {
                    return Err(self
                        .oversize_refusal(store, key, id, cap, total + 1)
                        .await?);
                }
                Err(e) => return Err(e),
            };
            total += chunk.len() as u64;
            if total > cap {
                return Err(self.oversize_refusal(store, key, id, cap, total).await?);
            }
            hasher.update(&chunk);
        }
        let sha = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Ok((total, sha))
    }

    /// Единый отказ oversize на confirm (#2484): объект удаляется,
    /// строка остаётся `pending`. Размер для текста — живой `head`
    /// (потоковые ветки точный размер не знают), фолбэк — оценка пути.
    async fn oversize_refusal(
        &self,
        store: &Arc<dyn crate::blobs::BlobStore>,
        key: &BlobKey,
        id: &AttachmentId,
        cap: u64,
        fallback_size: u64,
    ) -> UsecaseResult<UsecaseError> {
        let size = store
            .head(key)
            .await
            .ok()
            .flatten()
            .unwrap_or(fallback_size);
        store.delete(key).await?;
        Ok(UsecaseError::BlobTooBig(format!(
            "attachment {} object is {size} bytes over the {cap} limit \
             ([blob] attachment_max_bytes): the oversize object was deleted, the \
             attachment stays pending and its URL answers 404; reserve again \
             with a file within the limit",
            id.as_str()
        )))
    }

    pub(crate) async fn meta_inner(
        &self,
        repo: &Arc<dyn AttachmentRepo>,
        id: &AttachmentId,
    ) -> UsecaseResult<AttachmentMeta> {
        repo.get(id)
            .await?
            .ok_or_else(|| UsecaseError::Blob(format!("attachment {} not found", id.as_str())))
    }
}

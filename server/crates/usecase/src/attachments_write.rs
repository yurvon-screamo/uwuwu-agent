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
use uwuwu_domain::AttachmentId;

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
            store.delete(&key).await?;
            return Err(UsecaseError::BlobTooBig(format!(
                "attachment {} object is {size} bytes over the {cap} limit \
                 ([blob] attachment_max_bytes): the oversize object was deleted, the \
                 attachment stays pending and its URL answers 404; reserve again \
                 with a file within the limit",
                id.as_str()
            )));
        }
        // Поток под sha256 (#2484): инкрементный хэш и счётчик по
        // чанкам — объект до капа не материализуется целиком. Превышение
        // капа в потоке (объект заменён между head и чтением) карается
        // как head-oversize выше: объект удалён, строка pending.
        let (_declared, mut stream) = store.open_stream(&key, self.attachment_max_bytes()).await?;
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
            let chunk = chunk?;
            total += chunk.len() as u64;
            if total > cap {
                store.delete(&key).await?;
                return Err(UsecaseError::BlobTooBig(format!(
                    "attachment {} object is {total} bytes over the {cap} limit \
                     ([blob] attachment_max_bytes): the oversize object was deleted, the \
                     attachment stays pending and its URL answers 404; reserve again \
                     with a file within the limit",
                    id.as_str()
                )));
            }
            hasher.update(&chunk);
        }
        let sha = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        repo.mark_ready(id, total, &sha).await?;
        self.meta_inner(repo, id).await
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

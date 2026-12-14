//! Чтение и привязка вложений (#2374): метаданные, байты только
//! `ready`, связка свободных id с задачей/комментарием.

use super::attachments::{AttachmentMeta, AttachmentUseCase};
use crate::attachment_meta::AttachmentState;
use crate::blobs::BlobStream;
use crate::error::{UsecaseError, UsecaseResult};
use uwuwu_domain::AttachmentId;

impl AttachmentUseCase {
    pub async fn meta(&self, id: &AttachmentId) -> UsecaseResult<AttachmentMeta> {
        let (_, repo) = self.parts()?;
        self.meta_inner(repo, id).await
    }

    /// Поток байтов только `ready`-вложения (#2484): объект не
    /// материализуется в память — потребитель тянет чанки стрима.
    pub async fn open_ready(
        &self,
        id: &AttachmentId,
    ) -> UsecaseResult<(AttachmentMeta, Option<u64>, BlobStream)> {
        let (store, repo) = self.parts()?;
        let meta = self.meta_inner(repo, id).await?;
        if meta.state != AttachmentState::Ready {
            return Err(UsecaseError::Blob(format!(
                "attachment {} is not confirmed yet (state pending): its URL answers 404 \
                 until attachment_confirm succeeds",
                id.as_str()
            )));
        }
        let key = Self::key_of(&meta)?;
        // Declared возвращается наружу (#2484 Low ревью): Content-Length
        // отдачи обязан следовать за живым объектом, а не метой, которая
        // могла разойтись при перезаписи объекта под тем же ключом.
        let (declared, stream) = store.open_stream(&key, self.attachment_max_bytes()).await?;
        Ok((meta, declared, stream))
    }

    /// Предварительная проверка перед мутацией носителя: каждый id
    /// существует, принадлежит проекту и свободен (перепривязка —
    /// громкий отказ). UI-хендлеры зовут её до записи, `link` — сразу
    /// после успешной записи носителя.
    pub async fn validate_linkable(
        &self,
        ids: &[AttachmentId],
        project: &str,
    ) -> UsecaseResult<()> {
        let (_, repo) = self.parts()?;
        for id in ids {
            let meta = self.meta_inner(repo, id).await?;
            if meta.project != project {
                return Err(UsecaseError::Blob(format!(
                    "attachment {} belongs to project {} not {project}: refusing to link",
                    id.as_str(),
                    meta.project
                )));
            }
            if !meta.is_free() {
                return Err(UsecaseError::Blob(format!(
                    "attachment {} is already linked to task {:?} (comment {:?}): \
                     relinking is refused",
                    id.as_str(),
                    meta.task_number,
                    meta.comment_id
                )));
            }
        }
        Ok(())
    }

    pub async fn link(
        &self,
        ids: &[AttachmentId],
        task: i64,
        comment: Option<i64>,
        project: &str,
    ) -> UsecaseResult<()> {
        let (_, repo) = self.parts()?;
        self.validate_linkable(ids, project).await?;
        repo.link(ids, task, comment, project).await
    }

    pub async fn list_for_task(&self, task: i64) -> UsecaseResult<Vec<AttachmentMeta>> {
        let (_, repo) = self.parts()?;
        Ok(repo
            .list_for_task(task)
            .await?
            .into_iter()
            .filter(|m| m.state == AttachmentState::Ready)
            .collect())
    }
}

#[cfg(test)]
#[path = "attachments_link_tests.rs"]
mod attachments_link_tests;

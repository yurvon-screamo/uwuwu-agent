//! GC висячих/pending вложений (#2484): фоновый проход по образцу
//! env-gc — висячие не трогает ни один живой путь, ленивая уборка при
//! операциях их не увидит. Кандидат: старше TTL И (висячее без задачи
//! и комментария ИЛИ pending). Захват строки — охраняемое удаление
//! в репозитории (гонка с link/confirm проиграна молча), объект
//! бакета удаляется после захвата; URL убранного отвечает 404.

use super::attachments::{AttachmentGcReport, AttachmentUseCase};
use crate::error::UsecaseResult;

/// Потолок кандидатов за проход: следующий интервал довберёт.
const GC_BATCH: usize = 500;

impl AttachmentUseCase {
    /// Один проход GC. TTL 0 (`attachment_gc_ttl_secs = 0`) — пустой
    /// отчёт без касания носителей (kill-switch конфига). Сбой на
    /// отдельном элементе считается в `failed` и не останавливает
    /// проход; отказ листинга кандидатов — наружу (цикл логов).
    pub async fn gc_sweep(&self, now_ms: i64) -> UsecaseResult<AttachmentGcReport> {
        let ttl = self.attachment_gc_ttl_secs();
        if ttl == 0 {
            return Ok(AttachmentGcReport::default());
        }
        let (store, repo) = self.parts()?;
        let cutoff_ms = now_ms.saturating_sub((ttl * 1000) as i64);
        let candidates = repo.list_gc_candidates(cutoff_ms, GC_BATCH).await?;
        let mut report = AttachmentGcReport::default();
        for cand in &candidates {
            if !cand.is_gc_candidate(cutoff_ms) {
                continue;
            }
            let key = match Self::key_of(cand) {
                Ok(k) => k,
                Err(e) => {
                    report.failed += 1;
                    tracing::warn!(
                        event = "attachments.gc_candidate_failed",
                        id = %cand.id.as_str(),
                        key = %cand.blob_key,
                        error = %e,
                        "GC: ключ кандидата не прошёл гард — элемент пропущен"
                    );
                    continue;
                }
            };
            // Объём объекта для учёта: живой head, иначе строка.
            let object_size = match store.head(&key).await {
                Ok(Some(s)) => s,
                Ok(None) => 0,
                Err(_) => cand.size.unwrap_or(0),
            };
            let claimed = match repo.claim_gc_candidate(&cand.id, cutoff_ms).await {
                Ok(c) => c,
                Err(e) => {
                    report.failed += 1;
                    tracing::warn!(
                        event = "attachments.gc_claim_failed",
                        id = %cand.id.as_str(),
                        key = %key.as_str(),
                        error = %e,
                        "GC: захват кандидата упал — элемент пропущен до следующего прохода"
                    );
                    continue;
                }
            };
            let Some(_claimed) = claimed else {
                continue;
            };
            report.removed += 1;
            report.bytes += object_size;
            if let Err(e) = store.delete(&key).await {
                report.failed += 1;
                tracing::warn!(
                    event = "attachments.gc_object_delete_failed",
                    id = %cand.id.as_str(),
                    key = %key.as_str(),
                    error = %e,
                    "GC: строка вложения убрана, объект бакета удалить не вышло"
                );
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
#[path = "attachments_gc_tests.rs"]
mod attachments_gc_tests;

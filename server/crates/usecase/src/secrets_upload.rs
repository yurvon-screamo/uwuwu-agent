//! Файловый режим `secret_put` (#2621): значение не проходит через
//! контекст модели. Резерв выдаёт presigned PUT на временный объект
//! blob-бакета, агент заливает файл напрямую (curl из shell), confirm
//! читает объект сервером, кладёт значение в redb и удаляет временный
//! объект. Резерв одноразовый и живёт ровно TTL presigned PUT.

use crate::blobs::{build_key, content_type_for, BlobLimits, BlobPlace, BlobStore};
use crate::error::{UsecaseError, UsecaseResult};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;
use uwuwu_domain::{BlobKey, SecretKey};

/// Живой резерв файлового режима: байтов значения здесь нет и быть не
/// может — только адрес временного объекта и целевой секрет.
#[derive(Debug, Clone)]
pub(crate) struct SecretReservation {
    pub id: String,
    pub project: String,
    pub key: SecretKey,
    pub blob_key: BlobKey,
    pub description: Option<String>,
    pub expires_at: Instant,
}

/// Квитанция резерва: id и presigned PUT; значения нет по построению.
#[derive(Debug)]
pub struct SecretReserveReceipt {
    pub id: String,
    pub put_url: String,
    pub put_ttl_secs: u64,
    pub content_type: String,
}

/// Итог confirm: факт записи и размер; значения нет по построению.
#[derive(Debug)]
pub struct SecretConfirmReceipt {
    pub overwritten: bool,
    pub size: usize,
}

/// Исход захвата резерва: обычный отказ либо истёкший резерв,
/// которому confirm обязан удалить временный объект до отказа.
pub(crate) enum ClaimRefusal {
    Refused(UsecaseError),
    Expired(Box<SecretReservation>),
}

impl crate::SecretsUseCase {
    /// Стадия загрузки композиционного корня (#2621): тот же
    /// blob-носитель, что у вложений. Без неё reserve/confirm
    /// отказывают громко, инлайн-режим не страдает.
    pub fn attach_blob_store(&self, store: Arc<dyn BlobStore>, limits: BlobLimits) {
        *self.upload.lock().expect("upload lock") = Some((store, limits));
    }

    pub(crate) fn upload_parts(&self) -> UsecaseResult<(Arc<dyn BlobStore>, BlobLimits)> {
        self.upload
            .lock()
            .expect("upload lock")
            .clone()
            .ok_or_else(|| {
                UsecaseError::BlobNotConfigured(
                    "secret file upload staging is not configured \
                     (blob store UWUWU_S3_* unavailable): inline secret_put still works"
                        .into(),
                )
            })
    }

    pub(crate) fn reservations(
        &self,
    ) -> &std::sync::Mutex<std::collections::HashMap<String, SecretReservation>> {
        &self.reservations
    }

    /// Резерв под presigned PUT: проект и ключ проверяются до записи
    /// резерва; байты ещё не залиты, секрет не тронут.
    pub async fn reserve_upload(
        &self,
        project: &str,
        key: &SecretKey,
        description: Option<String>,
    ) -> UsecaseResult<SecretReserveReceipt> {
        self.project(project)?;
        self.store()?;
        let (store, limits) = self.upload_parts()?;
        self.prune_expired(&store).await;
        let id = Uuid::new_v4().to_string();
        let (blob_key, name) = build_key(
            &BlobPlace {
                project: project.trim().to_string(),
                task: None,
                filename: "value.bin".to_string(),
            },
            &id,
        )?;
        let content_type = content_type_for(&name);
        let reservation = SecretReservation {
            id: id.clone(),
            project: project.trim().to_string(),
            key: key.clone(),
            blob_key: blob_key.clone(),
            description,
            expires_at: Instant::now() + Duration::from_secs(limits.presign_put_ttl_secs),
        };
        self.reservations()
            .lock()
            .expect("reservations lock")
            .insert(id.clone(), reservation);
        Ok(SecretReserveReceipt {
            put_url: store.presign_put_url(&blob_key, &content_type),
            put_ttl_secs: limits.presign_put_ttl_secs,
            id,
            content_type,
        })
    }

    /// Истёкшие резервы прочищаются при следующем reserve; их
    /// временные объекты удаляются лучшим усилием — confirm по такому
    /// id всё равно откажет «not found»/«expired».
    async fn prune_expired(&self, store: &Arc<dyn BlobStore>) {
        let now = Instant::now();
        let expired: Vec<SecretReservation> = {
            let mut map = self.reservations().lock().expect("reservations lock");
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, r)| now >= r.expires_at)
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| map.remove(id)).collect()
        };
        for reservation in expired {
            self.delete_staged(store, &reservation.blob_key).await;
        }
    }

    /// Удаление временного объекта: громкий warn при сбое, ошибки не
    /// маскируют исход confirm/reserve.
    pub(crate) async fn delete_staged(&self, store: &Arc<dyn BlobStore>, key: &BlobKey) {
        if let Err(e) = store.delete(key).await {
            tracing::warn!(
                event = "secrets.upload_staged_delete_failed",
                key = %key.as_str(),
                error = %e,
                "временный объект секрета не удалён"
            );
        }
    }
    /// Захват резерва под confirm: совпадение по проекту/ключу —
    /// предварительное условие без сжигания; истёкший резерв
    /// удаляется и отказывается громко; валидный — изымается из
    /// карты (одноразовость против конкурентных confirm).
    pub(crate) fn claim_reservation(
        &self,
        project: &str,
        key: &SecretKey,
        id: &str,
    ) -> Result<SecretReservation, ClaimRefusal> {
        let mut map = self.reservations().lock().expect("reservations lock");
        let Some(found) = map.get(id) else {
            return Err(ClaimRefusal::Refused(UsecaseError::SecretIo(format!(
                "secret upload reservation {id} not found: unknown, already \
                 consumed or expired — reserve again with secret_put without value"
            ))));
        };
        if found.project != project || found.key != *key {
            return Err(ClaimRefusal::Refused(UsecaseError::SecretIo(format!(
                "secret upload reservation {id} was issued for \
                 secret:{}:{} — confirm refused, nothing was stored",
                found.project,
                found.key.as_str()
            ))));
        }
        let reservation = found.clone();
        map.remove(id);
        if Instant::now() >= reservation.expires_at {
            return Err(ClaimRefusal::Expired(Box::new(reservation)));
        }
        Ok(reservation)
    }
}

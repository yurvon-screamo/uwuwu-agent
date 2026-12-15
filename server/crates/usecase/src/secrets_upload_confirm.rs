//! Confirm файлового режима секретов (#2621): вторая impl-часть
//! (размерный канон режет модули по 200 строк).

use crate::blobs::BlobStore;
use crate::error::{UsecaseError, UsecaseResult};
use crate::secrets_upload::{SecretConfirmReceipt, SecretReservation};
use std::sync::Arc;
use std::time::Instant;
use uwuwu_domain::{SecretKey, SecretValue};

/// Исход захвата резерва: обычный отказ либо истёкший резерв,
/// которому confirm обязан удалить временный объект до отказа.
enum ClaimRefusal {
    Refused(UsecaseError),
    Expired(Box<SecretReservation>),
}

impl crate::SecretsUseCase {
    /// Подтверждение резерва: резерв обязан совпасть по id, проекту и
    /// ключу и не истёчь; объект обязан существовать, быть непустым,
    /// в капе `[blob] max_bytes` и валидным UTF-8. До записи значения
    /// объект читается сервером; после исхода (успех или терминальный
    /// отказ по содержимому) временный объект удаляется, резерв
    /// одноразовый. Confirm до загрузки байтов резерв не сжигает.
    pub async fn confirm_upload(
        &self,
        project: &str,
        key: &SecretKey,
        id: &str,
    ) -> UsecaseResult<SecretConfirmReceipt> {
        self.project(project)?;
        self.store()?;
        let (store, limits) = self.upload_parts()?;
        let reservation = match self.claim_reservation(project.trim(), key, id) {
            Ok(reservation) => reservation,
            Err(ClaimRefusal::Expired(reservation)) => {
                // Истёкший резерв: временный объект с байтами обязан
                // исчезнуть, а не остаться в бакете до следующего GC.
                self.delete_staged(&store, &reservation.blob_key).await;
                return Err(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} expired: \
                     reserve again with secret_put without value"
                )));
            }
            Err(ClaimRefusal::Refused(e)) => return Err(e),
        };
        let text = match self
            .read_staged_text(&store, &reservation, limits.max_bytes)
            .await?
        {
            Some(text) => text,
            None => {
                // Байтов ещё нет: резерв возвращается владельцу — PUT по
                // presigned URL ещё впереди, сжигать резерв рано.
                self.reservations()
                    .lock()
                    .expect("reservations lock")
                    .insert(reservation.id.clone(), reservation);
                return Err(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} has no uploaded object yet: \
                     PUT the bytes to the presigned URL from the reserve receipt, \
                     then confirm again"
                )));
            }
        };
        let size = text.len();
        let value = SecretValue::new(text);
        let overwritten = match &reservation.description {
            None => {
                self.put(&reservation.project, &reservation.key, &value)
                    .await?
            }
            Some(desc) => {
                self.put_entry(
                    &reservation.project,
                    &reservation.key,
                    Some(&value),
                    Some(desc),
                )
                .await?
                .0
            }
        };
        // Значение теперь только в redb: временная копия в бакете
        // обязана исчезнуть (лучшее усилие — громкий warn при сбое,
        // запись секрета при этом уже состоялась).
        self.delete_staged(&store, &reservation.blob_key).await;
        Ok(SecretConfirmReceipt { overwritten, size })
    }

    /// Чтение временной стадии: None — объекта ещё нет (резерв жив);
    /// терминальные отказы по содержимому объект уже удалили.
    async fn read_staged_text(
        &self,
        store: &Arc<dyn BlobStore>,
        reservation: &SecretReservation,
        cap: usize,
    ) -> UsecaseResult<Option<String>> {
        let id = reservation.id.as_str();
        let reference = format!(
            "secret:{}:{}",
            reservation.project,
            reservation.key.as_str()
        );
        let Some(size) = store.head(&reservation.blob_key).await? else {
            return Ok(None);
        };
        if size == 0 || size > cap as u64 {
            self.delete_staged(store, &reservation.blob_key).await;
            return Err(if size == 0 {
                UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} uploaded an empty object: \
                     refusing to store an empty secret under {reference}"
                ))
            } else {
                UsecaseError::BlobTooBig(format!(
                    "secret upload reservation {id} object is {size} bytes over the \
                     {cap} limit ([blob] max_bytes): the oversize object was deleted \
                     and nothing was stored under {reference}"
                ))
            });
        }
        let bytes = match store.get_bounded(&reservation.blob_key, cap).await {
            Ok(bytes) => bytes,
            Err(e) => {
                self.delete_staged(store, &reservation.blob_key).await;
                return Err(e);
            }
        };
        match String::from_utf8(bytes) {
            Ok(text) if !text.is_empty() => Ok(Some(text)),
            Ok(_) => {
                self.delete_staged(store, &reservation.blob_key).await;
                Err(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} uploaded an empty object: \
                     refusing to store an empty secret under {reference}"
                )))
            }
            Err(_) => {
                self.delete_staged(store, &reservation.blob_key).await;
                Err(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} object is not valid UTF-8: \
                     refusing to store it under {reference}"
                )))
            }
        }
    }

    /// Захват резерва под confirm: совпадение по проекту/ключу —
    /// предварительное условие без сжигания; истёкший резерв
    /// удаляется и отказывается громко; валидный — изымается из
    /// карты (одноразовость против конкурентных confirm).
    fn claim_reservation(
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

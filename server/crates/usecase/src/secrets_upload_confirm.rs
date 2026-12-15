//! Confirm файлового режима секретов (#2621): вторая impl-часть
//! (размерный канон режет модули по 200 строк).

use crate::blobs::BlobStore;
use crate::error::{UsecaseError, UsecaseResult};
use crate::secrets_upload::{ClaimRefusal, SecretConfirmReceipt, SecretReservation};
use std::sync::Arc;
use uwuwu_domain::{SecretKey, SecretValue};

/// Исход чтения временной стадии: транзиентный отказ носителей
/// (резерв возвращается владельцу, объект остаётся под повторный
/// confirm) либо терминальный по содержимому (объект уже удалён).
enum StagedRead {
    Transient(UsecaseError),
    Terminal(UsecaseError),
}

/// Исход завершения confirm после claim: резерв возвращается
/// владельцу (транзиентный отказ) либо отказ терминален и резерв
/// уже сожжён вместе с объектом.
enum FinishError {
    ReturnReservation(UsecaseError),
    Terminal(UsecaseError),
}

impl crate::SecretsUseCase {
    /// Подтверждение резерва: резерв обязан совпасть по id, проекту и
    /// ключу и не истёчь; объект обязан существовать, быть непустым,
    /// в капе `[blob] max_bytes` и валидным UTF-8. До записи значения
    /// объект читается сервером; после исхода (успех или терминальный
    /// отказ по содержимому) временный объект удаляется, резерв
    /// одноразовый. Confirm до загрузки байтов и транзиентные отказы
    /// носителей (чтение/запись) резерв не сжигают: резерв возвращается
    /// владельцу, временный объект остаётся под повторный confirm —
    /// иначе байты секрета осиротеют в бакете навсегда (ревью раунд 2).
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
        match self
            .finish_confirm(&store, &reservation, limits.max_bytes)
            .await
        {
            Ok(receipt) => {
                // Значение теперь только в redb: временная копия в
                // бакете обязана исчезнуть (лучшее усилие — громкий
                // warn при сбое, запись секрета уже состоялась).
                self.delete_staged(&store, &reservation.blob_key).await;
                Ok(receipt)
            }
            Err(FinishError::ReturnReservation(e)) => {
                self.return_reservation(reservation);
                Err(e)
            }
            Err(FinishError::Terminal(e)) => Err(e),
        }
    }

    /// Тело confirm после claim: чтение стадии и запись значения.
    /// Транзиентные отказы носителей помечены ReturnReservation —
    /// вызывающий возвращает резерв владельцу, staged-объект жив.
    async fn finish_confirm(
        &self,
        store: &Arc<dyn BlobStore>,
        reservation: &SecretReservation,
        cap: usize,
    ) -> Result<SecretConfirmReceipt, FinishError> {
        let text = match self.read_staged_text(store, reservation, cap).await {
            Ok(Some(text)) => text,
            Ok(None) => {
                // Байтов ещё нет: резерв возвращается владельцу — PUT по
                // presigned URL ещё впереди, сжигать резерв рано.
                return Err(FinishError::ReturnReservation(UsecaseError::SecretIo(
                    format!(
                        "secret upload reservation {} has no uploaded object yet: \
                         PUT the bytes to the presigned URL from the reserve receipt, \
                         then confirm again",
                        reservation.id
                    ),
                )));
            }
            Err(StagedRead::Transient(e)) => return Err(FinishError::ReturnReservation(e)),
            Err(StagedRead::Terminal(e)) => return Err(FinishError::Terminal(e)),
        };
        let size = text.len();
        let value = SecretValue::new(text);
        let overwritten = match &reservation.description {
            None => {
                self.put(&reservation.project, &reservation.key, &value)
                    .await
            }
            Some(desc) => self
                .put_entry(
                    &reservation.project,
                    &reservation.key,
                    Some(&value),
                    Some(desc),
                )
                .await
                .map(|(existed, _)| existed),
        };
        // Запись в носитель отказала: значение не записано, временный
        // объект обязан остаться под повторный confirm.
        let overwritten = overwritten.map_err(FinishError::ReturnReservation)?;
        Ok(SecretConfirmReceipt { overwritten, size })
    }

    /// Возврат резерва владельцу после транзиентного отказа: повторный
    /// confirm тем же id обязан пройти в пределах TTL (истёкший при
    /// следующем claim откажет и удалит объект).
    fn return_reservation(&self, reservation: SecretReservation) {
        self.reservations()
            .lock()
            .expect("reservations lock")
            .insert(reservation.id.clone(), reservation);
    }

    /// Чтение временной стадии: None — объекта ещё нет (резерв жив);
    /// транзиентные отказы носителей объект не трогают; терминальные
    /// отказы по содержимому объект уже удалили.
    async fn read_staged_text(
        &self,
        store: &Arc<dyn BlobStore>,
        reservation: &SecretReservation,
        cap: usize,
    ) -> Result<Option<String>, StagedRead> {
        let id = reservation.id.as_str();
        let reference = format!(
            "secret:{}:{}",
            reservation.project,
            reservation.key.as_str()
        );
        let Some(size) = store
            .head(&reservation.blob_key)
            .await
            .map_err(StagedRead::Transient)?
        else {
            return Ok(None);
        };
        if size == 0 || size > cap as u64 {
            self.delete_staged(store, &reservation.blob_key).await;
            return Err(StagedRead::Terminal(if size == 0 {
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
            }));
        }
        let bytes = match store.get_bounded(&reservation.blob_key, cap).await {
            Ok(bytes) => bytes,
            Err(e @ UsecaseError::BlobTooBig(_)) => {
                self.delete_staged(store, &reservation.blob_key).await;
                return Err(StagedRead::Terminal(e));
            }
            Err(e) => return Err(StagedRead::Transient(e)),
        };
        match String::from_utf8(bytes) {
            Ok(text) if !text.is_empty() => Ok(Some(text)),
            Ok(_) => {
                self.delete_staged(store, &reservation.blob_key).await;
                Err(StagedRead::Terminal(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} uploaded an empty object: \
                     refusing to store an empty secret under {reference}"
                ))))
            }
            Err(_) => {
                self.delete_staged(store, &reservation.blob_key).await;
                Err(StagedRead::Terminal(UsecaseError::SecretIo(format!(
                    "secret upload reservation {id} object is not valid UTF-8: \
                     refusing to store it under {reference}"
                ))))
            }
        }
    }
}

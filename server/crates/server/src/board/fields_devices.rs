//! Реестр устройств контура поверх PostgreSQL (#2415): CRUD по
//! образцу целей (поля_goals), журнал событий в той же транзакции.
//! Heartbeat пишет только метку видения — журнал на горячем пути
//! продюсера не заводим.

use super::PostgresBoard;
use crate::db;
use uwuwu_usecase::UsecaseResult;

/// Окно свежести статуса «онлайн» (#2415, решение владельца 1а):
/// устройство онлайн, пока `last_seen_ms` не старше 120 секунд.
pub const DEVICE_ONLINE_WINDOW_MS: i64 = 120_000;

/// Маркер дубля имени устройства в тексте ошибки адаптера:
/// обработчик маппит его в HTTP 409 с человеческим текстом.
pub const DEVICE_NAME_DUPLICATE: &str = "device_name_duplicate";

#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub id: i64,
    pub name: String,
    pub spec: String,
    pub last_seen_ms: i64,
}

fn is_unique_violation(e: &tokio_postgres::error::Error) -> bool {
    e.as_db_error()
        .map(|d| d.code().code() == "23505")
        .unwrap_or(false)
}

impl PostgresBoard {
    /// Список устройств: новые сверху (`ORDER BY id DESC`, как
    /// `unshift` в моке Stitch).
    pub async fn list_devices(&self) -> UsecaseResult<Vec<DeviceRow>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT id, name, spec, last_seen_ms FROM devices ORDER BY id DESC",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| DeviceRow {
                id: r.get("id"),
                name: r.get("name"),
                spec: r.get("spec"),
                last_seen_ms: r.get("last_seen_ms"),
            })
            .collect())
    }

    /// Регистрация устройства: `last_seen_ms` — момент подключения
    /// (новое устройство сразу «только что» и онлайн, как в моке).
    pub async fn create_device(&self, name: &str, spec: &str, now_ms: i64) -> UsecaseResult<i64> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let row = tx
            .query_one(
                "INSERT INTO devices (name, spec, last_seen_ms) VALUES ($1, $2, $3) RETURNING id",
                &[&name, &spec, &now_ms],
            )
            .await
            .map_err(|e| {
                if is_unique_violation(&e) {
                    db::err(DEVICE_NAME_DUPLICATE.to_string())
                } else {
                    db::map_err(e)
                }
            })?;
        let id: i64 = row.get("id");
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "device_create",
            &format!("{{\"device\":{id}}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(id)
    }

    /// Правка имени/конфигурации; `last_seen_ms` не трогается (как
    /// в моке). Затронутый ряд обязателен, журнал — в той же транзакции.
    /// Пустой патч (оба поля None) — существования достаточно:
    /// событие без изменений не пишем (#2415 ревью).
    pub async fn edit_device(
        &self,
        id: i64,
        name: Option<&str>,
        spec: Option<&str>,
    ) -> UsecaseResult<bool> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let exists = tx
            .query_opt("SELECT 1 FROM devices WHERE id = $1", &[&id])
            .await
            .map_err(db::map_err)?;
        if exists.is_none() {
            return Ok(false);
        }
        if name.is_none() && spec.is_none() {
            return Ok(true);
        }
        if let Some(n) = name {
            tx.execute("UPDATE devices SET name = $1 WHERE id = $2", &[&n, &id])
                .await
                .map_err(|e| {
                    if is_unique_violation(&e) {
                        db::err(DEVICE_NAME_DUPLICATE.to_string())
                    } else {
                        db::map_err(e)
                    }
                })?;
        }
        if let Some(s) = spec {
            tx.execute("UPDATE devices SET spec = $1 WHERE id = $2", &[&s, &id])
                .await
                .map_err(db::map_err)?;
        }
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "device_edit",
            &format!("{{\"device\":{id}}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(true)
    }

    /// Жёсткое отключение устройства (#2415, решение владельца 4):
    /// строка реестра удаляется целиком.
    pub async fn delete_device(&self, id: i64) -> UsecaseResult<bool> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute("DELETE FROM devices WHERE id = $1", &[&id])
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Ok(false);
        }
        super::event_as(
            &tx,
            None,
            "owner",
            None,
            "device_delete",
            &format!("{{\"device\":{id}}}"),
        )
        .await?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(true)
    }

    /// Heartbeat продюсера узла (#2415 контракт 1а): обновляет метку
    /// видения; будущий продюсер на узлах — отдельная строка.
    pub async fn heartbeat_device(&self, id: i64, now_ms: i64) -> UsecaseResult<Option<i64>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let row = client
            .query_opt(
                "UPDATE devices SET last_seen_ms = $1 WHERE id = $2 RETURNING last_seen_ms",
                &[&now_ms, &id],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.map(|r| r.get::<_, i64>("last_seen_ms")))
    }
}

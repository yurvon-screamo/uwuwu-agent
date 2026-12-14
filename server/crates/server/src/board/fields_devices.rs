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

/// Маркер гарда «устройство занято» (#2475, NFT-3): удаление или
/// выключение устройства с привязанными проектами либо в роли
/// дефолтного запрещено с причиной, а не молчаливый фолбэк.
pub const DEVICE_IN_USE: &str = "device_in_use";

#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub id: i64,
    pub name: String,
    pub spec: String,
    pub last_seen_ms: i64,
    /// Адрес гейтвея исполнителя (#2475); пустой — устройство не исполнитель.
    pub url: String,
    pub is_default: bool,
    pub enabled: bool,
    /// Проекты, привязанные к устройству (device_projects).
    pub projects: Vec<String>,
}

/// Правка устройства (#2475): все поля опциональны, пустой патч —
/// без события, как прежде. `projects` — полная замена привязок
/// устройства в той же транзакции.
pub struct DeviceEdit<'a> {
    pub name: Option<&'a str>,
    pub spec: Option<&'a str>,
    pub url: Option<&'a str>,
    pub is_default: Option<bool>,
    pub enabled: Option<bool>,
    pub projects: Option<Vec<String>>,
}

impl DeviceEdit<'_> {
    pub fn is_empty(&self) -> bool {
        matches!(
            (
                self.name,
                self.spec,
                self.url,
                self.is_default,
                self.enabled,
                self.projects.as_deref()
            ),
            (None, None, None, None, None, None)
        )
    }
}

pub(crate) fn is_unique_violation(e: &tokio_postgres::error::Error) -> bool {
    e.as_db_error()
        .map(|d| d.code().code() == "23505")
        .unwrap_or(false)
}

impl PostgresBoard {
    /// Список устройств: новые сверху (`ORDER BY id DESC`, как
    /// `unshift` в моке Stitch).
    pub async fn list_devices(&self) -> UsecaseResult<Vec<DeviceRow>> {
        let client = crate::db::checkout(self.pool(), "board.fields_devices")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT id, name, spec, last_seen_ms, url, is_default, enabled \
                 FROM devices ORDER BY id DESC",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        let mut devices: Vec<DeviceRow> = rows
            .iter()
            .map(|r| DeviceRow {
                id: r.get("id"),
                name: r.get("name"),
                spec: r.get("spec"),
                last_seen_ms: r.get("last_seen_ms"),
                url: r.get("url"),
                is_default: r.get("is_default"),
                enabled: r.get("enabled"),
                projects: Vec::new(),
            })
            .collect();
        let links = client
            .query(
                "SELECT project, device_id FROM device_projects ORDER BY project",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        for link in &links {
            let device_id: i64 = link.get("device_id");
            if let Some(d) = devices.iter_mut().find(|d| d.id == device_id) {
                d.projects.push(link.get("project"));
            }
        }
        Ok(devices)
    }

    /// Регистрация устройства: `last_seen_ms` — момент подключения
    /// (новое устройство сразу «только что» и онлайн, как в моке).
    pub async fn create_device(
        &self,
        name: &str,
        spec: &str,
        url: &str,
        is_default: bool,
        now_ms: i64,
    ) -> UsecaseResult<i64> {
        let mut client = crate::db::checkout(self.pool(), "board.fields_devices")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        if is_default {
            tx.execute(
                "UPDATE devices SET is_default = false WHERE is_default",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        }
        let row = tx
            .query_one(
                "INSERT INTO devices (name, spec, last_seen_ms, url, is_default, enabled) \
                 VALUES ($1, $2, $3, $4, $5, true) RETURNING id",
                &[&name, &spec, &now_ms, &url, &is_default],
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

    /// Heartbeat продюсера узла (#2415 контракт 1а): обновляет метку
    /// видения; будущий продюсер на узлах — отдельная строка.
    pub async fn heartbeat_device(&self, id: i64, now_ms: i64) -> UsecaseResult<Option<i64>> {
        let client = crate::db::checkout(self.pool(), "board.fields_devices")
            .await
            .map_err(db::map_err)?;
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

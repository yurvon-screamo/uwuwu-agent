//! Правка и удаление устройств с гардами NFT-3 (#2475): занятое
//! устройство (привязки проектов или роль дефолта) нельзя выключить
//! или удалить — сначала переназначить. Привязки, маршруты роутера
//! и spawn_settings — в fields_device_bindings.rs (гейт размеров).

use super::fields_device_bindings::apply_device_projects;
use super::fields_devices::{
    is_unique_violation, DeviceEdit, DEVICE_IN_USE, DEVICE_NAME_DUPLICATE,
};
use super::PostgresBoard;
use crate::db;
use uwuwu_usecase::UsecaseResult;

/// Занято ли устройство привязками или ролью дефолта (гард NFT-3).
async fn device_in_use(
    tx: &deadpool_postgres::Transaction<'_>,
    id: i64,
) -> UsecaseResult<Option<bool>> {
    let row = tx
        .query_opt("SELECT is_default FROM devices WHERE id = $1", &[&id])
        .await
        .map_err(db::map_err)?;
    let Some(row) = row else { return Ok(None) };
    let is_default: bool = row.get("is_default");
    let bound: i64 = tx
        .query_one(
            "SELECT count(*) FROM device_projects WHERE device_id = $1",
            &[&id],
        )
        .await
        .map_err(db::map_err)?
        .get(0);
    Ok(Some(is_default || bound > 0))
}

impl PostgresBoard {
    /// Правка устройства; `last_seen_ms` не трогается. Пустой патч —
    /// только проверка существования, без события (#2415 ревью).
    /// Выключение занятого устройства — отказ DEVICE_IN_USE (#2475).
    pub async fn edit_device(&self, id: i64, edit: &DeviceEdit<'_>) -> UsecaseResult<bool> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let Some(in_use) = device_in_use(&tx, id).await? else {
            return Ok(false);
        };
        if edit.is_empty() {
            return Ok(true);
        }
        if edit.enabled == Some(false) && (in_use || edit.is_default == Some(true)) {
            return Err(db::err(DEVICE_IN_USE.to_string()));
        }
        if let Some(n) = edit.name {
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
        if let Some(s) = edit.spec {
            tx.execute("UPDATE devices SET spec = $1 WHERE id = $2", &[&s, &id])
                .await
                .map_err(db::map_err)?;
        }
        if let Some(u) = edit.url {
            tx.execute("UPDATE devices SET url = $1 WHERE id = $2", &[&u, &id])
                .await
                .map_err(db::map_err)?;
        }
        if edit.is_default == Some(true) {
            tx.execute(
                "UPDATE devices SET is_default = false WHERE is_default AND id <> $1",
                &[&id],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(d) = edit.is_default {
            tx.execute(
                "UPDATE devices SET is_default = $1 WHERE id = $2",
                &[&d, &id],
            )
            .await
            .map_err(db::map_err)?;
        }
        if let Some(e) = edit.enabled {
            tx.execute("UPDATE devices SET enabled = $1 WHERE id = $2", &[&e, &id])
                .await
                .map_err(db::map_err)?;
        }
        if let Some(projects) = &edit.projects {
            apply_device_projects(&tx, id, projects).await?;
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

    /// Жёсткое отключение (#2415): занятое устройство (привязки или
    /// дефолт) отказом DEVICE_IN_USE — сначала переназначить (#2475).
    pub async fn delete_device(&self, id: i64) -> UsecaseResult<bool> {
        let mut client = self.pool().get().await.map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        if device_in_use(&tx, id).await?.unwrap_or(false) {
            return Err(db::err(DEVICE_IN_USE.to_string()));
        }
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
}

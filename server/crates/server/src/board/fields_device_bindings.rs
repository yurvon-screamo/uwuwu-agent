//! Привязки проектов к устройствам, источник маршрутов роутера
//! и синглтон карт моделей спавна (spawn_settings) (#2475).

use super::PostgresBoard;
use crate::db;
use std::collections::HashMap;
use uwuwu_usecase::{DeviceRoute, UsecaseResult};

/// Полная замена привязок устройства внутри транзакции: проекты
/// из списка уходят этому устройству (от другого — отвязываются),
/// прочие связи устройства сбрасываются.
pub(crate) async fn apply_device_projects(
    tx: &deadpool_postgres::Transaction<'_>,
    id: i64,
    projects: &[String],
) -> UsecaseResult<()> {
    tx.execute("DELETE FROM device_projects WHERE device_id = $1", &[&id])
        .await
        .map_err(db::map_err)?;
    for project in projects {
        tx.execute("DELETE FROM device_projects WHERE project = $1", &[project])
            .await
            .map_err(db::map_err)?;
        tx.execute(
            "INSERT INTO device_projects (project, device_id) VALUES ($1, $2)",
            &[project, &id],
        )
        .await
        .map_err(db::map_err)?;
    }
    Ok(())
}

impl PostgresBoard {
    /// Маршруты роутера спавна (#2475): все устройства с привязками.
    pub async fn list_device_routes(&self) -> UsecaseResult<Vec<DeviceRoute>> {
        Ok(self
            .list_devices()
            .await?
            .into_iter()
            .map(|d| DeviceRoute {
                name: d.name,
                url: d.url,
                is_default: d.is_default,
                enabled: d.enabled,
                projects: d.projects,
            })
            .collect())
    }

    /// Карты моделей спавна (синглтон spawn_settings, #2475):
    /// основные модели, фолбэк-модели алиасов (#2738), назначения.
    /// Значение алиаса в JSON — строка (без фолбэка) или объект
    /// {main, fallback} — обе формы читаются.
    pub async fn get_spawn_settings(
        &self,
    ) -> UsecaseResult<
        Option<(
            HashMap<String, String>,
            HashMap<String, String>,
            HashMap<String, String>,
        )>,
    > {
        let client = crate::db::checkout(self.pool(), "board.fields_device_bindings")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT aliases_json, assignments_json FROM spawn_settings WHERE id = 1",
                &[],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else { return Ok(None) };
        let raw: serde_json::Value =
            serde_json::from_str(row.get("aliases_json")).map_err(|e| db::err(e.to_string()))?;
        let obj = raw
            .as_object()
            .ok_or_else(|| db::err("spawn_settings.aliases_json: не объект".to_string()))?;
        let mut aliases: HashMap<String, String> = HashMap::new();
        let mut fallbacks: HashMap<String, String> = HashMap::new();
        for (key, value) in obj {
            match value {
                serde_json::Value::String(main) => {
                    aliases.insert(key.clone(), main.clone());
                }
                serde_json::Value::Object(spec) => {
                    let main = spec.get("main").and_then(|v| v.as_str()).ok_or_else(|| {
                        db::err(format!("spawn_settings.aliases.{key}: нет main"))
                    })?;
                    aliases.insert(key.clone(), main.to_string());
                    if let Some(fb) = spec.get("fallback").and_then(|v| v.as_str()) {
                        fallbacks.insert(key.clone(), fb.to_string());
                    }
                }
                _ => {
                    return Err(db::err(format!(
                        "spawn_settings.aliases.{key}: значение не строка/объект"
                    )));
                }
            }
        }
        let assignments: HashMap<String, String> =
            serde_json::from_str(row.get("assignments_json"))
                .map_err(|e| db::err(e.to_string()))?;
        Ok(Some((aliases, fallbacks, assignments)))
    }

    /// Запись карт моделей спавна; валидация полноты — у вызывающего
    /// (`SpawnModels::from_config_with_fallbacks`), здесь только носитель.
    /// Алиас с фолбэком пишется объектом {main, fallback}, без — строкой.
    pub async fn update_spawn_settings(
        &self,
        aliases: &HashMap<String, String>,
        fallbacks: &HashMap<String, String>,
        assignments: &HashMap<String, String>,
    ) -> UsecaseResult<()> {
        let client = crate::db::checkout(self.pool(), "board.fields_device_bindings")
            .await
            .map_err(db::map_err)?;
        let mut encoded = serde_json::Map::new();
        for (key, main) in aliases {
            match fallbacks.get(key) {
                Some(fb) => {
                    encoded.insert(
                        key.clone(),
                        serde_json::json!({ "main": main, "fallback": fb }),
                    );
                }
                None => {
                    encoded.insert(key.clone(), serde_json::Value::String(main.clone()));
                }
            }
        }
        let aliases_json = serde_json::to_string(&serde_json::Value::Object(encoded))
            .map_err(|e| db::err(e.to_string()))?;
        let assignments_json =
            serde_json::to_string(assignments).map_err(|e| db::err(e.to_string()))?;
        client
            .execute(
                "INSERT INTO spawn_settings (id, aliases_json, assignments_json) \
                 VALUES (1, $1, $2) \
                 ON CONFLICT (id) DO UPDATE \
                 SET aliases_json = EXCLUDED.aliases_json, \
                     assignments_json = EXCLUDED.assignments_json",
                &[&aliases_json, &assignments_json],
            )
            .await
            .map_err(db::map_err)?;
        Ok(())
    }
}

//! Агрегатные метрики карточек проектов (#2508 S4, контракт К4):
//! одним запросом по всем проектам, без N+1 из UI. Вынесено из
//! `list_projects` (ui.rs) ради канона размера файла 200/100.

use std::collections::HashMap;

/// Метрики доски одного проекта для карточки списка проектов.
#[derive(Clone, Copy, Default)]
pub(crate) struct ProjectMetrics {
    /// Задачи со статусом «Needs attention».
    pub needs_attention: i64,
    /// Задачи группы «В работе» (Design..Testing review).
    pub in_work: i64,
    /// Все задачи проекта со статусом не Deleted (включая Done).
    pub total: i64,
    /// MAX(updated_at) в мс эпохи; None — задач у проекта нет.
    pub last_activity_ms: Option<i64>,
}

/// Агрегат по всем проектам одним SQL. Ошибка пула/запроса —
/// Err вызывающему: список проектов отвечает ошибкой (баннер UI
/// покажет причину), а не успехом с нулевыми метриками (Low раунда 2).
pub(crate) async fn project_metrics(
    pg: &crate::board::PostgresBoard,
) -> Result<HashMap<String, ProjectMetrics>, String> {
    let mut metrics: HashMap<String, ProjectMetrics> = HashMap::new();
    let client = match pg.pool().get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                event = "projects.metrics_pool_failed",
                error = %e,
                "пул недоступен при расчёте метрик проектов"
            );
            return Err(e.to_string());
        }
    };
    let rows = client
        .query(
            "SELECT project, \
             count(*) FILTER (WHERE status = 'Needs attention'), \
             count(*) FILTER (WHERE status IN ('Design', 'Plan review', \
                 'In Progress', 'Result review', 'Testing', 'Testing review')), \
             count(*), \
             floor(extract(epoch from max(updated_at)) * 1000)::bigint \
             FROM tasks WHERE status <> 'Deleted' GROUP BY project",
            &[],
        )
        .await;
    match rows {
        Ok(rows) => {
            for r in &rows {
                metrics.insert(
                    r.get::<_, String>(0),
                    ProjectMetrics {
                        needs_attention: r.get(1),
                        in_work: r.get(2),
                        total: r.get(3),
                        last_activity_ms: r.get(4),
                    },
                );
            }
        }
        Err(e) => {
            tracing::warn!(
                event = "projects.metrics_failed",
                error = %e,
                "метрики карточек проектов не посчитались"
            );
            return Err(e.to_string());
        }
    }
    Ok(metrics)
}

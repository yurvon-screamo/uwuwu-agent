//! Переход после connect и ветка connect-404 (#2684): подтверждающий
//! GET классифицируется отдельной таблицей; неоднозначный исход
//! добирается поллингом GET до 5 с (решение владельца 17.12.2026).

use super::super::mcp::{mcp_uwuwu_probe, query_encode, McpProbe};
use super::super::*;
use super::classify_transition_http;
use std::sync::Arc;
use uwuwu_usecase::{McpSurfaceOutcome, McpSurfaceStore};

/// Интервал добора подтверждающего GET в неоднозначной ветке.
const CONFIRM_POLL_MS: u64 = 500;
/// Потолок добора: 5 с поллинга GET (решение владельца 17.12.2026).
const CONFIRM_BUDGET_MS: u64 = 5_000;

/// Вердикт подтверждающего GET по таблице решения (#2684).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfirmGet {
    /// GET 404 — кандидат в мёртвые (решение — реестр boot-pass).
    Dead,
    /// 2xx с записью uwuwu любого статуса — локация существует.
    Exists,
    /// Всё прочее (2xx без записи, 3xx, прочие 4xx, 5xx) — добор.
    Ambiguous,
}

/// Таблица подтверждающего GET: статусная часть.
pub(super) fn classify_confirm_get(status: reqwest::StatusCode, resp: &Value) -> ConfirmGet {
    if status.as_u16() == 404 {
        return ConfirmGet::Dead;
    }
    if status.is_success() {
        return match mcp_uwuwu_probe(resp) {
            McpProbe::Transient => ConfirmGet::Ambiguous,
            McpProbe::Connected | McpProbe::Terminal(_) => ConfirmGet::Exists,
        };
    }
    ConfirmGet::Ambiguous
}

type SurfaceStore = Arc<dyn McpSurfaceStore>;

impl OpencodeClient {
    /// POST connect-перехода: статус как есть; транспортный отказ —
    /// McpPreflight-hold (прежняя семантика ensure #2658).
    pub(super) async fn mcp_connect_status(
        &self,
        directory: &str,
    ) -> UsecaseResult<reqwest::StatusCode> {
        let url = format!(
            "/experimental/mcp/{server}/connect?location%5Bdirectory%5D={}",
            query_encode(directory),
            server = "uwuwu"
        );
        self.call(None, &url, reqwest::Method::POST, None)
            .await
            .map(|(status, _resp)| status)
            .map_err(|e| match e {
                UsecaseError::ExecutorTransport(msg) => UsecaseError::McpPreflight(format!(
                    "mcp connect transport (server {}, directory {directory}): {msg}",
                    self.base
                )),
                other => other,
            })
    }

    /// Один подтверждающий GET: транспортный отказ — неоднозначно
    /// (добор решит), а не проброс ошибки вызывающему.
    async fn mcp_confirm_get(&self, directory: &str) -> ConfirmGet {
        let url = format!("/mcp?location%5Bdirectory%5D={}", query_encode(directory));
        match self.call(None, &url, reqwest::Method::GET, None).await {
            Ok((status, resp)) => classify_confirm_get(status, &resp),
            Err(_) => ConfirmGet::Ambiguous,
        }
    }

    /// Успешный connect: опрос connected → watermark → снятие отметки
    /// мёртвой → событие. Опрос не дошёл до connected — отметка и
    /// watermark не трогаются.
    pub(super) async fn mcp_finish_transition(
        &self,
        directory: &str,
        store: &SurfaceStore,
        current: &str,
    ) -> UsecaseResult<McpSurfaceOutcome> {
        self.poll_mcp_connected(directory).await?;
        store.mcp_surface_set(&self.base, directory, current);
        store.mcp_surface_dead_clear(&self.base, directory);
        tracing::info!(
            event = "mcp_surface.transitioned",
            base = %self.base,
            directory,
            surface = %current,
            "локация переподключена под текущую поверхность тулов"
        );
        Ok(McpSurfaceOutcome::Transitioned)
    }

    /// Ветка connect-404 (#2684): подтверждающий GET (+добор 5 с при
    /// неоднозначности). Exists → connect №2 сразу; Dead → реестр
    /// только boot-pass при доказанной базе, иначе громкий Session;
    /// неоднозначно после добора — громкий Session без отметки.
    pub(super) async fn mcp_transition_after_404(
        &self,
        directory: &str,
        allow_dead: bool,
        store: &SurfaceStore,
        current: &str,
    ) -> UsecaseResult<McpSurfaceOutcome> {
        let started = Instant::now();
        let mut verdict = self.mcp_confirm_get(directory).await;
        while verdict == ConfirmGet::Ambiguous
            && started.elapsed().as_millis() as u64 <= CONFIRM_BUDGET_MS
        {
            tokio::time::sleep(Duration::from_millis(CONFIRM_POLL_MS)).await;
            verdict = self.mcp_confirm_get(directory).await;
        }
        match verdict {
            ConfirmGet::Exists => {
                let status = self.mcp_connect_status(directory).await?;
                if status.is_success() {
                    self.mcp_finish_transition(directory, store, current).await
                } else {
                    // Повторный 404 после доказанного существования —
                    // прежняя громкая таблица перехода, в реестр никогда.
                    classify_transition_http(status, "mcp_connect")?;
                    Ok(McpSurfaceOutcome::Fresh)
                }
            }
            ConfirmGet::Dead => {
                if allow_dead && store.mcp_surface_dead_proven(&self.base) {
                    store.mcp_surface_dead_mark(&self.base, directory);
                    tracing::warn!(
                        event = "mcp_surface.location_dead_marked",
                        base = %self.base,
                        directory,
                        "каталог локации мёртв (GET 404 подтверждён) — отметка в реестре, \
                         следующие boot пропустят без HTTP"
                    );
                    Ok(McpSurfaceOutcome::SkippedDead)
                } else {
                    OpencodeClient::check(reqwest::StatusCode::NOT_FOUND, "mcp_connect")?;
                    Ok(McpSurfaceOutcome::Fresh)
                }
            }
            ConfirmGet::Ambiguous => {
                OpencodeClient::check(reqwest::StatusCode::NOT_FOUND, "mcp_connect")?;
                Ok(McpSurfaceOutcome::Fresh)
            }
        }
    }
}

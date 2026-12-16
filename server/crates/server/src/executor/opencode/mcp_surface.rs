//! Актуализация снимка MCP-каталога serve под текущую поверхность
//! тулов сервера (#2658). Контракт — ветка A пробы P0 (2026-12-16,
//! протокол в теле #2658): connect-only на уже-connected локации —
//! полный re-init снимка (MCP-процесс serve перезапускается,
//! tools/list запрашивается заново), идущие сессии видят новый
//! каталог mid-life без респавна. Watermark per (serve base,
//! directory) пишется только после подтверждённого connected —
//! ложный watermark конструкцией невозможен.

use super::mcp::query_encode;
use super::*;

/// Хэш поверхности: отсортированный набор имён tool_descriptors()
/// (FNV-1a по байтам имён с разделителем). Значение формата
/// «count:hex» — счёт несёт диагностику без чтения стора.
pub(super) fn surface_hash_of(names: &[String]) -> String {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    let mut hash: u64 = 0xcbf2_9ce5_8422_2325;
    for name in &sorted {
        for &b in name.as_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{}:{hash:016x}", sorted.len())
}

/// Текущая поверхность сервера из собственного реестра тулов.
pub(super) fn surface_hash() -> String {
    let names: Vec<String> = crate::api::tool_descriptors()
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    surface_hash_of(&names)
}

/// Классификация HTTP-исхода перехода (#2658): 2xx — выполнен;
/// 5xx — McpPreflight-hold (бюджет спавна не заряжается, повтор —
/// следующий спавн/тик); прочий не-2xx (400/401/404 — устройство
/// без experimental-ручки) — громкий Session через check, как
/// таблица решения 2 префлайта (#2519).
pub(super) fn classify_transition_http(
    status: reqwest::StatusCode,
    context: &str,
) -> UsecaseResult<()> {
    if status.is_success() {
        return Ok(());
    }
    if status.is_server_error() {
        return Err(UsecaseError::McpPreflight(format!(
            "{context}: HTTP {status}"
        )));
    }
    OpencodeClient::check(status, context)
}

impl OpencodeClient {
    /// Watermark-стор поверхности MCP (#2658): фабрика сервера кладёт
    /// StateStore; без него preflight — прежний status-only (#2519).
    pub fn with_surface_store(
        mut self,
        store: std::sync::Arc<dyn uwuwu_usecase::McpSurfaceStore>,
    ) -> Self {
        self.surface_store = Some(store);
        self
    }

    /// Сверка watermark локации с текущей поверхностью (#2658):
    /// stale/отсутствует → connect-переход → опрос connected в
    /// бюджете поллинга → запись watermark. Транспортный отказ
    /// вызова перехода — McpPreflight-hold (как 5xx); гейтовый
    /// Session-заглушка из call пробрасывается как есть.
    /// Ok(true) — переход выполнен; Ok(false) — уже свежая (или
    /// стор не подключён: легаси status-only режим).
    pub(super) async fn mcp_surface_ensure(&self, directory: &str) -> UsecaseResult<bool> {
        let Some(store) = self.surface_store.clone() else {
            return Ok(false);
        };
        let current = surface_hash();
        if store.mcp_surface_get(&self.base, directory).as_deref() == Some(current.as_str()) {
            return Ok(false);
        }
        let url = format!(
            "/experimental/mcp/{server}/connect?location%5Bdirectory%5D={}",
            query_encode(directory),
            server = "uwuwu"
        );
        let (status, _resp) = self
            .call(None, &url, reqwest::Method::POST, None)
            .await
            .map_err(|e| match e {
                UsecaseError::ExecutorTransport(msg) => UsecaseError::McpPreflight(format!(
                    "mcp connect transport (server {}, directory {directory}): {msg}",
                    self.base
                )),
                other => other,
            })?;
        classify_transition_http(status, "mcp_connect")?;
        self.poll_mcp_connected(directory).await?;
        store.mcp_surface_set(&self.base, directory, &current);
        tracing::info!(
            event = "mcp_surface.transitioned",
            base = %self.base,
            directory,
            surface = %current,
            "локация переподключена под текущую поверхность тулов"
        );
        Ok(true)
    }

    /// Boot-pass/preflight-обёртка над ensure (гейтвейная ручка
    /// trait): та же сверка watermark; без стора — no-op false.
    pub(super) async fn mcp_surface_refresh_op(&self, directory: &str) -> UsecaseResult<bool> {
        self.mcp_surface_ensure(directory).await
    }
}

#[cfg(test)]
#[path = "mcp_surface_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mcp_surface_preflight_tests.rs"]
mod preflight_tests;

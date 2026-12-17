//! Актуализация снимка MCP-каталога serve под текущую поверхность
//! тулов сервера (#2658). Контракт — ветка A пробы P0 (2026-12-16,
//! протокол в теле #2658): connect-only на уже-connected локации —
//! полный re-init снимка (MCP-процесс serve перезапускается,
//! tools/list запрашивается заново), идущие сессии видят новый
//! каталог mid-life без респавна. Watermark per (serve base,
//! directory) пишется только после подтверждённого connected —
//! ложный watermark конструкцией невозможен.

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

/// Контекст поверхности MCP (#2684): watermark-стор и параметры
/// добора подтверждающего GET (прод-дефолт 5 000 / 500 мс — решением
/// владельца 17.12.2026). Живёт в этом модуле: поля клиента на
/// `executor/opencode.rs` уводили файл за канон 200 строк.
#[derive(Clone)]
pub(super) struct SurfaceCtx {
    pub(super) store: std::sync::Arc<dyn uwuwu_usecase::McpSurfaceStore>,
    pub(super) confirm_budget_ms: u64,
    pub(super) confirm_poll_ms: u64,
}

impl OpencodeClient {
    /// Watermark-стор поверхности MCP (#2658): фабрика сервера кладёт
    /// StateStore; без него preflight — прежний status-only (#2519).
    pub fn with_surface_store(
        mut self,
        store: std::sync::Arc<dyn uwuwu_usecase::McpSurfaceStore>,
    ) -> Self {
        self.surface_ctx = Some(SurfaceCtx {
            store,
            confirm_budget_ms: 5_000,
            confirm_poll_ms: 500,
        });
        self
    }

    /// Сверка watermark локации с текущей поверхностью (#2658):
    /// stale/отсутствует → connect-переход → опрос connected в
    /// бюджете поллинга → запись watermark. Транспортный отказ
    /// вызова перехода — McpPreflight-hold (как 5xx); гейтовый
    /// Session-заглушка из call пробрасывается как есть.
    /// `allow_dead` — путь boot-pass (#2684): только он читает реестр
    /// мёртвых и пишет отметки; префлайт передаёт false.
    pub(super) async fn mcp_surface_ensure(
        &self,
        directory: &str,
        allow_dead: bool,
    ) -> UsecaseResult<uwuwu_usecase::McpSurfaceOutcome> {
        use uwuwu_usecase::McpSurfaceOutcome;
        let Some(ctx) = self.surface_ctx.clone() else {
            return Ok(McpSurfaceOutcome::Fresh);
        };
        let store = &ctx.store;
        let current = surface_hash();
        // Порядок (#2684): сначала watermark (Fresh), потом реестр.
        if store.mcp_surface_get(&self.base, directory).as_deref() == Some(current.as_str()) {
            store.mcp_surface_dead_clear(&self.base, directory);
            return Ok(McpSurfaceOutcome::Fresh);
        }
        if allow_dead && store.mcp_surface_dead_marked(&self.base, directory) {
            tracing::info!(
                event = "mcp_surface.location_skipped_dead",
                base = %self.base,
                directory,
                "локация в реестре мёртвых — пропуск без HTTP"
            );
            return Ok(McpSurfaceOutcome::SkippedDead);
        }
        let status = self.mcp_connect_status(directory).await?;
        if status.is_success() {
            return self.mcp_finish_transition(directory, store, &current).await;
        }
        if status.as_u16() != 404 {
            classify_transition_http(status, "mcp_connect")?;
            return Ok(McpSurfaceOutcome::Fresh);
        }
        self.mcp_transition_after_404(directory, allow_dead, &ctx, &current)
            .await
    }

    /// Boot-pass-обёртка над ensure (гейтвейная ручка trait):
    /// тот же путь, которому разрешён реестр мёртвых (#2684).
    pub(super) async fn mcp_surface_refresh_op(
        &self,
        directory: &str,
    ) -> UsecaseResult<uwuwu_usecase::McpSurfaceOutcome> {
        self.mcp_surface_ensure(directory, true).await
    }
}

#[path = "mcp_surface_transition.rs"]
mod transition;

#[cfg(test)]
#[path = "mcp_surface_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mcp_surface_preflight_tests.rs"]
mod preflight_tests;

#[cfg(test)]
#[path = "mcp_surface_dead_tests.rs"]
mod dead_tests;

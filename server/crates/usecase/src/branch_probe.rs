//! Фактическая проба доставки ветки (#2610): реализация порта
//! `BranchDeliveryProbe` на канале исполнителя — тот же носитель, что
//! у env-gc (bootstrap-сессия в чекауте доски + прямой `run_shell`
//! без LLM-поворота). Сервер на Railway чекаутов не видит, поэтому
//! локального git здесь нет и быть не может.
//!
//! Перед своей сессией адаптер делает self-reap по образцу
//! `reap_stale_bootstraps` env-gc: листинг сессий шлюза доски, снос
//! только точного титула «branch-probe ‹board›», которые не busy и
//! не обновлялись дольше бюджета пробы с запасом. Utёкшая от
//! неудачного delete прошлого раза сессия сносится именно здесь —
//! отдельного прохода у пробы нет.

use crate::ports::{
    AgentSessionGateway, BranchDelivery, BranchDeliveryProbe, Clock, SessionInfo, SessionSpec,
};
use crate::router::Gateway;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use uwuwu_domain::{AgentSlot, SpawnModel};

/// Текст скрипта пробы: один источник правды адаптера и shell-теста
/// (`server/ops/branch-delivery-probe.sh`).
pub const PROBE_SCRIPT: &str = include_str!("../../../ops/branch-delivery-probe.sh");

/// Титул bootstrap-сессии пробы — точный ключ self-reap.
pub fn branch_probe_title(board: &str) -> String {
    format!("branch-probe {board}")
}

/// Контекст доски для пробы: проект (маршрут к Gateway исполнителя)
/// и мастер-чекаут (cwd bootstrap-сессии).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardProbeCtx {
    pub project: String,
    pub checkout: String,
}

/// Запас self-reap поверх бюджета shell (ms): живая конкурентная
/// проба моложе бюджета не трогается, утёкшая старше — сносится.
const REAP_MARGIN_MS: u64 = 60_000;
/// Попытки гашения своей bootstrap-сессии (прецедент env-gc).
const DELETE_ATTEMPTS: u32 = 3;

/// Проба доставки на Gateway исполнителя: доска → (проект, чекаут)
/// из проводки main; Gateway резолвится по проекту в момент пробы
/// (роутер устройств динамический, #2475).
pub struct GatewayBranchProbe {
    boards: HashMap<String, BoardProbeCtx>,
    gateway_for: Arc<dyn Fn(&str) -> Gateway + Send + Sync>,
    boot_model: SpawnModel,
    clock: Arc<dyn Clock>,
    deadline_ms: u64,
}

impl GatewayBranchProbe {
    pub fn new(
        boards: HashMap<String, BoardProbeCtx>,
        gateway_for: Arc<dyn Fn(&str) -> Gateway + Send + Sync>,
        boot_model: SpawnModel,
        clock: Arc<dyn Clock>,
        deadline_ms: u64,
    ) -> Self {
        Self {
            boards,
            gateway_for,
            boot_model,
            clock,
            deadline_ms,
        }
    }

    /// Self-reap утёкших probe-сессий этой доски (план #2610 раунд 2):
    /// точный титул, не busy, старше бюджета пробы с запасом. Листинг
    /// недоступен — проба идёт дальше (рип — гигиена, не вердикт).
    async fn reap_stale_probes(&self, gateway: &Gateway, board: &str) {
        let Ok(list) = gateway.list_sessions().await else {
            tracing::warn!(
                event = "branch_probe.list_failed",
                board,
                "Список сессий недоступен — self-reap пропущен, проба продолжается"
            );
            return;
        };
        let title = branch_probe_title(board);
        let now = self.clock.now_ms();
        let stale_after = self.deadline_ms.saturating_add(REAP_MARGIN_MS);
        for s in &list {
            if !reapable(s, &title, now, stale_after) {
                continue;
            }
            if let Err(e) = gateway.delete_session(&s.id).await {
                tracing::warn!(
                    event = "branch_probe.reap_failed",
                    board,
                    session = %s.id,
                    error = %e,
                    "Протухшая probe-сессия не снесена — попробует следующая проба"
                );
            }
        }
    }

    /// Гашение своей сессии с ретраями — при любом исходе пробы;
    /// итог громко в лог (утёкшую снесёт self-reap следующей пробы).
    async fn delete_probe_session(&self, gateway: &Gateway, board: &str, session: &str) {
        for attempt in 1..=DELETE_ATTEMPTS {
            match gateway.delete_session(session).await {
                Ok(()) => return,
                Err(e) if attempt < DELETE_ATTEMPTS => {
                    tracing::warn!(
                        event = "branch_probe.delete_retry",
                        board,
                        attempt,
                        error = %e,
                        "Гашение probe-сессии не прошло — ретрай"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        event = "branch_probe.not_deleted",
                        board,
                        session,
                        error = %e,
                        "Probe-сессия не погашена — снесёт self-reap следующей пробы"
                    );
                }
            }
        }
    }
}

/// Условие self-reap (#2610): точный титул пробы этой доски, сессия
/// не busy и старше порога по `updated_ms`.
fn reapable(s: &SessionInfo, title: &str, now_ms: u64, stale_after_ms: u64) -> bool {
    s.title == title && !s.busy && now_ms.saturating_sub(s.updated_ms) > stale_after_ms
}

/// Команда run_shell: текст скрипта как есть (heredoc в bash -s,
/// ветка — $1). Ветка валидирована BranchName выше; кавычка всё
/// равно экранируется.
fn probe_command(branch: &str) -> String {
    let quoted = branch.replace('\'', "'\\''");
    format!(
        "bash -s -- '{quoted}' <<'UWUWU_BRANCH_PROBE_EOF'\n{}\nUWUWU_BRANCH_PROBE_EOF",
        PROBE_SCRIPT.trim_end()
    )
}

/// Парсинг грамматики «BRANCH-PROBE …» (parse-all по токенам, как
/// вердикты env-gc): error-токен — Unknown с причиной; ahead=0 —
/// Delivered; ahead>0 — Undelivered; нет строки/полей — Unknown.
fn parse_probe_output(text: &str) -> BranchDelivery {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("BRANCH-PROBE") {
            continue;
        }
        let fields: HashMap<&str, &str> = parts
            .filter_map(|tok| tok.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        if let Some(reason) = fields.get("error") {
            return BranchDelivery::Unknown {
                reason: (*reason).to_string(),
            };
        }
        let ahead = fields.get("ahead").and_then(|v| v.parse::<u64>().ok());
        let Some(ahead) = ahead else {
            return BranchDelivery::Unknown {
                reason: "unparseable probe output".to_string(),
            };
        };
        return if ahead == 0 {
            BranchDelivery::Delivered
        } else {
            BranchDelivery::Undelivered {
                ahead,
                form: fields.get("form").unwrap_or(&"").to_string(),
                main: fields.get("main").unwrap_or(&"").to_string(),
            }
        };
    }
    BranchDelivery::Unknown {
        reason: "unparseable probe output".to_string(),
    }
}

#[async_trait]
impl BranchDeliveryProbe for GatewayBranchProbe {
    async fn probe(&self, board: &str, branch: &str) -> BranchDelivery {
        let Some(ctx) = self.boards.get(board) else {
            return BranchDelivery::Unknown {
                reason: format!("no delivery probe context for board «{board}»"),
            };
        };
        let gateway = (self.gateway_for)(&ctx.project);
        self.reap_stale_probes(&gateway, board).await;
        let session = match gateway
            .create_session(&SessionSpec {
                directory: ctx.checkout.clone(),
                title: branch_probe_title(board),
                custom_agent: None,
                agent: AgentSlot::Default,
                model: self.boot_model.model.clone(),
                variant: self.boot_model.variant.clone(),
                bootstrap: true,
            })
            .await
        {
            Ok(id) => id,
            Err(e) => {
                return BranchDelivery::Unknown {
                    reason: format!("probe session create failed: {e}"),
                };
            }
        };
        let outcome = gateway
            .run_shell(&session, &probe_command(branch), self.deadline_ms)
            .await;
        self.delete_probe_session(&gateway, board, &session).await;
        match outcome {
            Err(e) => BranchDelivery::Unknown {
                reason: format!("probe shell failed: {e}"),
            },
            Ok(None) => BranchDelivery::Unknown {
                reason: "probe shell produced no output before deadline".to_string(),
            },
            Ok(Some(text)) => parse_probe_output(&text),
        }
    }
}

#[cfg(test)]
#[path = "branch_probe_tests.rs"]
mod tests;

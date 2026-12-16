//! Фактическая проба доставки ветки (#2610): реализация порта
//! `BranchDeliveryProbe` на канале исполнителя — тот же носитель, что
//! у env-gc (bootstrap-сессия в чекауте доски + прямой `run_shell`
//! без LLM-поворота). Сервер на Railway чекаутов не видит, поэтому
//! локального git здесь нет и быть не может.
//!
//! Перед своей сессией адаптер делает self-reap по образцу
//! `reap_stale_bootstraps` env-gc: листинг сессий шлюза доски, снос
//! только точного титула «branch-probe ‹board›», которые не busy и
//! не обновлялись дольше бюджета пробы с запасом. Утёкшая от
//! неудачного delete прошлого раза сессия сносится именно здесь —
//! отдельного прохода у пробы нет.

use crate::ports::{BranchDelivery, BranchDeliveryProbe, Clock, SessionSpec};
use crate::router::Gateway;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use uwuwu_domain::{AgentSlot, SpawnModel};

mod parse;
mod sequence;
mod sessions;
#[cfg(test)]
use parse::reapable;
use sequence::{probe_in, Attempt};

/// Титул bootstrap-сессии пробы — точный ключ self-reap.
pub fn branch_probe_title(board: &str) -> String {
    format!("branch-probe {board}")
}

/// Контекст доски для пробы: проект (маршрут к Gateway исполнителя),
/// мастер-чекаут (cwd первой bootstrap-сессии) и корень env задач
/// (фолбэк в env-репо строки при no-branch-ref в чекауте доски —
/// мультирепо-доски вида 1xgames, #2708).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardProbeCtx {
    pub project: String,
    pub checkout: String,
    pub env_root: String,
}

/// Запас self-reap поверх бюджета shell (ms): живая конкурентная
/// проба моложе бюджета не трогается, утёкшая старше — сносится.
const REAP_MARGIN_MS: u64 = 60_000;

/// Бюджет shell пробы (ms) для проводки main: операция — только
/// git fetch плюс rev-list на исполнителе, отдельный короткий
/// бюджет вместо env-gc дедлайна вердиктов (Low ревью #2610):
/// зависший исполнитель не держит операторское закрытие минутами.
pub const PROBE_DEADLINE_MS: u64 = 120_000;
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
}

/// Имя ветки пригодно для примитивной цепочки без кавычек
/// (#2708): только alphanumeric и `. _ / - +`. Всё остальное
/// (кавычки, `;`, `$`, пробелы — BranchName их частично
/// допускает) проба отклоняет честным Unknown без shell-вызова.
fn branch_shell_safe(branch: &str) -> bool {
    !branch.is_empty()
        && branch
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '/' | '-' | '+'))
}

impl GatewayBranchProbe {
    /// Одна попытка в чекауте `directory`: bootstrap-сессия,
    /// примитивная цепочка, гашение сессии при любом исходе.
    async fn attempt_in_dir(
        &self,
        gateway: &Gateway,
        board: &str,
        directory: &str,
        branch: &str,
    ) -> Attempt {
        let session = match gateway
            .create_session(&SessionSpec {
                directory: directory.to_string(),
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
                return Attempt::ShellFailed(format!("probe session create failed: {e}"));
            }
        };
        let attempt = probe_in(gateway, &session, branch, self.deadline_ms).await;
        self.delete_probe_session(gateway, board, &session).await;
        attempt
    }
}

#[async_trait]
impl BranchDeliveryProbe for GatewayBranchProbe {
    async fn probe(&self, board: &str, branch: &str, number: u64) -> BranchDelivery {
        let finish = |outcome: BranchDelivery| -> BranchDelivery {
            if let BranchDelivery::Unknown { reason } = &outcome {
                tracing::warn!(
                    event = "branch_probe.unknown",
                    board,
                    branch,
                    number,
                    reason = %reason,
                    "Проба доставки недоступна — закрытие строки откажет fail-closed"
                );
            }
            outcome
        };
        let Some(ctx) = self.boards.get(board) else {
            return finish(BranchDelivery::Unknown {
                reason: format!("no delivery probe context for board «{board}»"),
            });
        };
        if !branch_shell_safe(branch) {
            return finish(BranchDelivery::Unknown {
                reason: "branch name is not shell-safe for probe".to_string(),
            });
        }
        let gateway = (self.gateway_for)(&ctx.project);
        self.reap_stale_probes(&gateway, board).await;
        let first = self
            .attempt_in_dir(&gateway, board, &ctx.checkout, branch)
            .await;
        // Фолбэк (#2708): ветки нет в чекауте доски (мультирепо-доска)
        // или чекаут доски не ходит в свой remote (fetch 403 на
        // game-service, живой случай #1871) — env-репо строки на том
        // же исполнителе (другой remote/креды). Если env-попытка
        // тоже NoBranch — исход доски сохраняется (причина честнее).
        let mut attempt = first;
        if matches!(attempt, Attempt::NoBranch | Attempt::ShellFailed(_))
            && !ctx.env_root.trim().is_empty()
        {
            let env_dir = format!("{}/{}/repo", ctx.env_root.trim_end_matches('/'), number);
            let env_attempt = self.attempt_in_dir(&gateway, board, &env_dir, branch).await;
            // Доска выигрывает при двойном провале (её причина —
            // первая и конкретная, напр. fetch 403), env — во всех
            // остальных исходах, кроме собственного NoBranch.
            let board_failed = matches!(attempt, Attempt::ShellFailed(_));
            let env_failed = matches!(env_attempt, Attempt::ShellFailed(_));
            if !matches!(env_attempt, Attempt::NoBranch) && !(board_failed && env_failed) {
                attempt = env_attempt;
            }
        }
        finish(attempt.into_delivery())
    }
}

#[cfg(test)]
#[path = "branch_probe_tests.rs"]
mod tests;

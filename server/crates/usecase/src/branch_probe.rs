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

use crate::ports::{BranchDelivery, BranchDeliveryProbe, Clock};
use crate::router::Gateway;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use uwuwu_domain::SpawnModel;

mod common;
mod outcome;
mod parse;
mod remote;
mod sequence;
mod sessions;
#[cfg(test)]
use parse::reapable;
use parse::repo_url_from_pr;
use sequence::Attempt;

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

#[async_trait]
impl BranchDeliveryProbe for GatewayBranchProbe {
    async fn probe(
        &self,
        board: &str,
        branch: &str,
        number: u64,
        pr_url: Option<&str>,
    ) -> BranchDelivery {
        let started = std::time::Instant::now();
        let finish = |outcome: BranchDelivery| -> BranchDelivery {
            outcome::log_probe_outcome(board, branch, number, &outcome, started);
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
            .attempt_in_dir(&gateway, board, &ctx.checkout, branch, None)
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
            let env_attempt = self
                .attempt_in_dir(&gateway, board, &env_dir, branch, None)
                .await;
            // Доска выигрывает при двойном провале (её причина —
            // первая и конкретная, напр. fetch 403), env — во всех
            // остальных исходах, кроме собственного NoBranch.
            let board_failed = matches!(attempt, Attempt::ShellFailed(_));
            let env_failed = matches!(env_attempt, Attempt::ShellFailed(_));
            if !matches!(env_attempt, Attempt::NoBranch) && !(board_failed && env_failed) {
                attempt = env_attempt;
            }
        }
        // Третья попытка (#2708): ветка может жить в репозитории из
        // PR-ячейки, которого нет среди локальных клонов исполнителя
        // (живой случай #1871: lucky-tale-game на GitLab). Определённый
        // вердикт remote-попытки перекрывает Unknown локальных попыток.
        if matches!(attempt, Attempt::NoBranch | Attempt::ShellFailed(_)) {
            if let Some(url) = pr_url.and_then(repo_url_from_pr) {
                let dir = if ctx.env_root.trim().is_empty() {
                    ctx.checkout.clone()
                } else {
                    format!("{}/{}/repo", ctx.env_root.trim_end_matches('/'), number)
                };
                let remote = self
                    .attempt_in_dir(&gateway, board, &dir, branch, Some(&url))
                    .await;
                if matches!(remote, Attempt::Delivered | Attempt::Undelivered { .. }) {
                    attempt = remote;
                }
            }
        }
        finish(attempt.into_delivery())
    }
}

#[cfg(test)]
#[path = "branch_probe_tests.rs"]
pub(crate) mod tests;

//! Лог исхода пробы доставки (#2709): одно структурированное
//! событие `branch_probe.outcome` на каждый исход адаптера —
//! диагностика поломки пробы по логу сервера, а не только по
//! выводу shell-канала (инстанс #2705). Уровень: info при
//! Delivered, warn при Undelivered и Unknown.

use crate::ports::BranchDelivery;
use std::time::Instant;

/// Исход одной пробы: board, branch, number, outcome и duration_ms
/// всегда; Undelivered дополнительно ahead/form/main, Unknown —
/// reason. duration_ms от входа пробы (бюджет —
/// `PROBE_DEADLINE_MS`). Событие superset прежнего warn-only
/// `branch_probe.unknown` (#2708): те же board/branch/number/reason.
pub(super) fn log_probe_outcome(
    board: &str,
    branch: &str,
    number: u64,
    outcome: &BranchDelivery,
    started: Instant,
) {
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match outcome {
        BranchDelivery::Delivered => tracing::info!(
            event = "branch_probe.outcome",
            board,
            branch,
            number,
            outcome = "Delivered",
            duration_ms,
            "Исход пробы доставки ветки: доставлено"
        ),
        BranchDelivery::Undelivered { ahead, form, main } => tracing::warn!(
            event = "branch_probe.outcome",
            board,
            branch,
            number,
            outcome = "Undelivered",
            ahead,
            form,
            main,
            duration_ms,
            "Исход пробы доставки ветки: ветка впереди main"
        ),
        BranchDelivery::Unknown { reason } => tracing::warn!(
            event = "branch_probe.outcome",
            board,
            branch,
            number,
            outcome = "Unknown",
            reason,
            duration_ms,
            "Исход пробы доставки ветки: проба недоступна"
        ),
    }
}

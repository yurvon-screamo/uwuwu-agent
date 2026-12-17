//! Пин лога исхода пробы (#2709): одно событие `branch_probe.outcome`
//! на каждый исход адаптера — info при Delivered, warn при
//! Undelivered/Unknown, поля board/branch/number/outcome/duration_ms
//! всегда. Отдельный файл: родительский `branch_probe_tests.rs` у
//! канона 200 строк вплотную. Захват слоя tracing — по образцу
//! `BlindShrinkCapture` (`tasks/write_tests.rs`). Цепочка команд —
//! примитивная (#2708): ответы фейка по очереди run_shell.
//! Детерминизм захвата держится на глобальном роутере `.init_array`
//! (`pipeline/degraded_list_support.rs`): он ставит
//! `Interest::always` до старта тестовых потоков; без него первый
//! заход потока без диспетчера на callsite фиксирует
//! `Interest::never` (tracing-core, прецеденты `BlindShrinkCapture`
//! и `EventTrap`).

use super::super::fake::{FakeGateway, ShellOutcome};
use super::super::{make_probe, queue_to_main, HEX};
use super::outcome_capture::{Captured, OutcomeCapture};
use crate::ports::{BranchDelivery, BranchDeliveryProbe};
use std::sync::Arc;

/// Прогон пробы под захватом: ровно события исхода из слоя.
async fn probe_with_capture(
    fake: Arc<FakeGateway>,
    board: &str,
    branch: &str,
) -> (BranchDelivery, Vec<Captured>) {
    use tracing_subscriber::prelude::*;
    let capture = OutcomeCapture::default();
    let dispatcher = tracing::Dispatch::new(tracing_subscriber::registry().with(capture.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatcher);
    let out = make_probe(fake).probe(board, branch, 2709, None).await;
    let events = capture
        .0
        .lock()
        .expect("захват исхода пробы")
        .iter()
        .filter(|e| e.field_norm("event").as_deref() == Some("branch_probe.outcome"))
        .cloned()
        .collect();
    (out, events)
}

fn assert_duration(ev: &Captured) -> u64 {
    let raw = ev
        .field_norm("duration_ms")
        .expect("duration_ms назван в событии исхода");
    raw.parse::<u64>()
        .unwrap_or_else(|_| panic!("duration_ms — число миллисекунд: {raw:?}"))
}

#[tokio::test]
async fn delivered_logs_info_outcome_with_board_branch_duration() {
    let mut fake = FakeGateway::new(ShellOutcome::None);
    // Задержка шлюза: duration_ms защищён нижней границей, мутант
    // «константа 0» краснеет (Low ревью раунда 1).
    fake.shell_delay_ms = 20;
    let fake = Arc::new(fake);
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "0\n", HEX, "0\n"]);
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu", "work/task-1").await;
    assert_eq!(out, BranchDelivery::Delivered);
    assert_eq!(events.len(), 1, "ровно одно событие исхода: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "INFO", "успех пробы — info: {ev:?}");
    assert_eq!(ev.field_norm("board").as_deref(), Some("Задачи uwuwu"));
    assert_eq!(ev.field_norm("branch").as_deref(), Some("work/task-1"));
    assert_eq!(ev.field_norm("number").as_deref(), Some("2709"));
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Delivered"));
    let duration_ms = assert_duration(ev);
    assert!(
        duration_ms >= 20,
        "duration_ms меряет реальное время пробы (задержка фейка 20 мс × цепочка): {duration_ms}"
    );
    assert!(ev.field("ahead").is_none(), "Delivered без ahead: {ev:?}");
    assert!(ev.field("reason").is_none(), "Delivered без reason: {ev:?}");
}

#[tokio::test]
async fn undelivered_logs_warn_outcome_with_ahead_form_main() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "2\n", HEX, "0\n"]);
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu", "work/task-1").await;
    assert_eq!(
        out,
        BranchDelivery::Undelivered {
            ahead: 2,
            form: "remote".to_string(),
            main: "master".to_string(),
        }
    );
    assert_eq!(events.len(), 1, "ровно одно событие исхода: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "WARN", "недоставлено — warn: {ev:?}");
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Undelivered"));
    assert_eq!(ev.field_norm("ahead").as_deref(), Some("2"));
    assert_eq!(ev.field_norm("form").as_deref(), Some("remote"));
    assert_eq!(ev.field_norm("main").as_deref(), Some("master"));
    assert_duration(ev);
}

#[tokio::test]
async fn unknown_logs_warn_outcome_with_reason() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Err("transport".into())));
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu", "work/task-1").await;
    assert!(
        matches!(&out, BranchDelivery::Unknown { reason } if reason.contains("shell failed")),
        "транспорт — Unknown с причиной: {out:?}"
    );
    assert_eq!(events.len(), 1, "ровно одно событие исхода: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "WARN", "Unknown — warn: {ev:?}");
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Unknown"));
    let reason = ev.field_norm("reason").expect("причина названа");
    assert!(
        reason.contains("shell failed"),
        "причина в событии: {reason}"
    );
    assert_duration(ev);
}

#[tokio::test]
async fn unknown_without_board_context_also_logged() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    let (out, events) = probe_with_capture(fake, "Чужая доска", "work/task-1").await;
    assert!(
        matches!(out, BranchDelivery::Unknown { .. }),
        "без контекста — Unknown: {out:?}"
    );
    assert_eq!(events.len(), 1, "ранний возврат тоже в лог: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "WARN");
    assert_eq!(ev.field_norm("board").as_deref(), Some("Чужая доска"));
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Unknown"));
    let reason = ev.field_norm("reason").expect("причина названа");
    assert!(
        reason.contains("no delivery probe context"),
        "причина в событии: {reason}"
    );
    assert_duration(ev);
}

#[tokio::test]
async fn unsafe_branch_rejection_also_logged() {
    // Ранний возврат branch_shell_safe (#2708) обязана держать
    // воронка finish, как прочие возвраты (Low ревью раунда 1).
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    let (out, events) = probe_with_capture(fake.clone(), "Задачи uwuwu", "work/a'b;touch").await;
    assert!(
        matches!(&out, BranchDelivery::Unknown { reason } if reason.contains("shell-safe")),
        "не-shell-safe имя — Unknown: {out:?}"
    );
    assert_eq!(events.len(), 1, "ранний возврат тоже в лог: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "WARN");
    assert_eq!(ev.field_norm("branch").as_deref(), Some("work/a'b;touch"));
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Unknown"));
    let reason = ev.field_norm("reason").expect("причина названа");
    assert!(reason.contains("shell-safe"), "причина в событии: {reason}");
    assert_duration(ev);
    assert!(
        fake.commands.lock().expect("lock").is_empty(),
        "shell не вызван при отклонённом имени"
    );
}

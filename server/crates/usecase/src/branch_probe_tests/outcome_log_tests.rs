//! Пин лога исхода пробы (#2709): одно событие `branch_probe.outcome`
//! на каждый исход адаптера — info при Delivered, warn при
//! Undelivered/Unknown, поля board/branch/number/outcome/duration_ms
//! всегда. Отдельный файл: родительский `branch_probe_tests.rs` у
//! канона 200 строк вплотную. Захват слоя tracing — по образцу
//! `BlindShrinkCapture` (`tasks/write_tests.rs`). Цепочка команд —
//! примитивная (#2708): ответы фейка по очереди run_shell.

use super::super::fake::{FakeGateway, ShellOutcome};
use super::super::{make_probe, queue_to_main, HEX};
use crate::ports::{BranchDelivery, BranchDeliveryProbe};
use std::sync::{Arc, Mutex};

#[derive(Default, Clone)]
struct OutcomeCapture(Arc<Mutex<Vec<Captured>>>);

#[derive(Debug, Clone)]
struct Captured {
    level: String,
    fields: Vec<(String, String)>,
}

impl Captured {
    fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Строковое поле без кавычек debug-формы: слой видит str- и
    /// debug-запись в зависимости от типа значения у вызова.
    fn field_norm(&self, name: &str) -> Option<String> {
        self.field(name).map(|v| v.trim_matches('"').to_string())
    }
}

struct OutcomeVisitor<'a>(&'a mut Vec<(String, String)>);

impl tracing::field::Visit for OutcomeVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
}

impl<S> tracing_subscriber::layer::Layer<S> for OutcomeCapture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = Vec::new();
        event.record(&mut OutcomeVisitor(&mut fields));
        self.0.lock().expect("захват исхода пробы").push(Captured {
            level: event.metadata().level().to_string(),
            fields,
        });
    }
}

/// Прогон пробы под захватом: ровно события исхода из слоя.
async fn probe_with_capture(
    fake: Arc<FakeGateway>,
    board: &str,
) -> (BranchDelivery, Vec<Captured>) {
    use tracing_subscriber::prelude::*;
    let capture = OutcomeCapture::default();
    let dispatcher = tracing::Dispatch::new(tracing_subscriber::registry().with(capture.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatcher);
    let out = make_probe(fake).probe(board, "work/task-1", 2709).await;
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

fn assert_duration(ev: &Captured) {
    let raw = ev
        .field_norm("duration_ms")
        .expect("duration_ms назван в событии исхода");
    assert!(
        raw.parse::<u64>().is_ok(),
        "duration_ms — число миллисекунд: {raw:?}"
    );
}

#[tokio::test]
async fn delivered_logs_info_outcome_with_board_branch_duration() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "0\n", HEX, "0\n"]);
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu").await;
    assert_eq!(out, BranchDelivery::Delivered);
    assert_eq!(events.len(), 1, "ровно одно событие исхода: {events:?}");
    let ev = &events[0];
    assert_eq!(ev.level, "INFO", "успех пробы — info: {ev:?}");
    assert_eq!(ev.field_norm("board").as_deref(), Some("Задачи uwuwu"));
    assert_eq!(ev.field_norm("branch").as_deref(), Some("work/task-1"));
    assert_eq!(ev.field_norm("number").as_deref(), Some("2709"));
    assert_eq!(ev.field_norm("outcome").as_deref(), Some("Delivered"));
    assert_duration(ev);
    assert!(ev.field("ahead").is_none(), "Delivered без ahead: {ev:?}");
    assert!(ev.field("reason").is_none(), "Delivered без reason: {ev:?}");
}

#[tokio::test]
async fn undelivered_logs_warn_outcome_with_ahead_form_main() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "2\n", HEX, "0\n"]);
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu").await;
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
    let (out, events) = probe_with_capture(fake, "Задачи uwuwu").await;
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
    let (out, events) = probe_with_capture(fake, "Чужая доска").await;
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

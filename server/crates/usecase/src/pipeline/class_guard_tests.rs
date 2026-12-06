//! Матрица исходов гарда пары классов (#1933) на шве `ConflictSink`:
//! объяснение один раз на эпизод, парковка с ретраем, отказы не теряются.

use super::class_guard::{applies, guard_row, run, ClassGuard, ConflictSink, CONFLICT_COMMENT};
use crate::error::UsecaseResult;
use crate::pipeline::tick::TickOutcome;
use crate::pipeline::tick_tests::MemState;
use crate::ports::{StatusDelivery, TickStateStore};
use async_trait::async_trait;
use std::sync::Mutex;
use uwuwu_domain::{Status, Task};

/// Шов-фейк: журнал вызовов плюс включаемые отказы.
struct Sink {
    explain_fails: bool,
    park_fails: bool,
    delivery: StatusDelivery,
    log: Mutex<Vec<String>>,
}

impl Sink {
    fn new(delivery: StatusDelivery) -> Self {
        Self {
            explain_fails: false,
            park_fails: false,
            delivery,
            log: Mutex::default(),
        }
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

#[async_trait]
impl ConflictSink for Sink {
    fn board(&self) -> &str {
        "b"
    }
    async fn explain(&self, number: u64, text: &str) -> UsecaseResult<()> {
        if self.explain_fails {
            return Err(crate::error::UsecaseError::Board("explain мок".into()));
        }
        assert_eq!(
            text, CONFLICT_COMMENT,
            "гард объясняет фиксированным текстом"
        );
        self.log.lock().unwrap().push(format!("explain#{number}"));
        Ok(())
    }
    async fn park(&self, number: u64) -> UsecaseResult<StatusDelivery> {
        self.log.lock().unwrap().push(format!("park#{number}"));
        if self.park_fails {
            return Err(crate::error::UsecaseError::Board("park мок".into()));
        }
        Ok(self.delivery.clone())
    }
}

fn pair_task(status: Status) -> Task {
    let mut t = Task::new(7, "t".into(), status);
    t.set_direct(true);
    t.set_fact_track(true);
    t
}

fn confirmed() -> StatusDelivery {
    StatusDelivery::Confirmed {
        actual: "Needs attention".into(),
    }
}

fn state() -> MemState {
    MemState::empty()
}

#[tokio::test]
async fn pair_is_explained_once_then_parked() {
    let sink = Sink::new(confirmed());
    let st = state();
    let t = pair_task(Status::InProgress);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::Parked);
    // второй тик: пара та же — объяснение не повторяется, парковка идёт
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::Parked);
    assert_eq!(sink.log(), vec!["explain#7", "park#7", "park#7"]);
}

#[tokio::test]
async fn unverified_park_is_reported_and_retried_without_second_comment() {
    let sink = Sink::new(StatusDelivery::Unverified {
        reason: "read lag".into(),
    });
    let st = state();
    let t = pair_task(Status::ReviewResult);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::ParkedUnverified);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::ParkedUnverified);
    assert_eq!(
        sink.log(),
        vec!["explain#7", "park#7", "park#7"],
        "парковка ретраится, второго объяснения нет"
    );
}

#[tokio::test]
async fn park_failure_keeps_the_explanation_single() {
    let mut sink = Sink::new(confirmed());
    sink.park_fails = true;
    let st = state();
    let t = pair_task(Status::Design);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::ParkFailed);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::ParkFailed);
    assert_eq!(
        sink.log(),
        vec!["explain#7", "park#7", "park#7"],
        "второго объяснения нет"
    );
}

#[tokio::test]
async fn explain_failure_leaves_the_row_free() {
    let mut sink = Sink::new(confirmed());
    sink.explain_fails = true;
    let st = state();
    let t = pair_task(Status::InProgress);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::ExplainFailed);
    assert!(sink.log().is_empty(), "ни объяснения, ни парковки");
    assert!(
        !st.class_conflict_explained("b", 7),
        "маркер не записан — повтор следующим тиком"
    );
}

#[tokio::test]
async fn neither_flag_alone_is_guarded() {
    let sink = Sink::new(confirmed());
    let st = state();
    let mut direct = Task::new(8, "t".into(), Status::InProgress);
    direct.set_direct(true);
    assert_eq!(run(&sink, &st, &direct).await, ClassGuard::Clear);
    let mut fact = Task::new(9, "t".into(), Status::InProgress);
    fact.set_fact_track(true);
    assert_eq!(
        run(&sink, &st, &fact).await,
        ClassGuard::Clear,
        "одиночный fact_track — легальная форма после среза A"
    );
    // пара на строке вне активной стадии (очередь) — не гардится
    assert_eq!(
        run(&sink, &st, &pair_task(Status::Todo)).await,
        ClassGuard::Clear
    );
    assert!(sink.log().is_empty(), "ни объяснения, ни парковки");
}

#[tokio::test]
async fn marker_is_cleared_when_the_pair_is_gone() {
    let sink = Sink::new(confirmed());
    let st = state();
    let t = pair_task(Status::InProgress);
    assert_eq!(run(&sink, &st, &t).await, ClassGuard::Parked);
    assert!(st.class_conflict_explained("b", 7));
    let plain = Task::new(7, "t".into(), Status::InProgress);
    assert_eq!(run(&sink, &st, &plain).await, ClassGuard::Clear);
    assert!(
        !st.class_conflict_explained("b", 7),
        "пара ушла — эпизод закрыт, новый объяснится"
    );
}

#[tokio::test]
async fn guard_row_maps_outcomes_to_counters() {
    // Парковка — счётчик классов и снятие с тика.
    let sink = Sink::new(confirmed());
    let mut out = TickOutcome::default();
    assert!(guard_row(&sink, &state(), &pair_task(Status::InProgress), &mut out).await);
    assert_eq!((out.classes_conflict, out.actions_failed), (1, 0));

    // Отказ объяснения — строка не снимается, тик посчитал отказ.
    let mut broken = Sink::new(confirmed());
    broken.explain_fails = true;
    let mut out = TickOutcome::default();
    assert!(!guard_row(&broken, &state(), &pair_task(Status::InProgress), &mut out).await);
    assert_eq!((out.classes_conflict, out.actions_failed), (0, 1));

    // Отказ парковки — снятие с тика и отказ в счёте.
    let mut broken = Sink::new(confirmed());
    broken.park_fails = true;
    let mut out = TickOutcome::default();
    assert!(guard_row(&broken, &state(), &pair_task(Status::Design), &mut out).await);
    assert_eq!((out.classes_conflict, out.actions_failed), (0, 1));

    // Неподтверждённая парковка (read-лаг) — своё плечо: строка тоже
    // снимается с тика и считается парковкой. Без этого случая развод
    // общего плеча `Parked | ParkedUnverified` тихо пустил бы read-лаг
    // в обычный путь.
    let unverified = Sink::new(StatusDelivery::Unverified {
        reason: "read lag".into(),
    });
    let mut out = TickOutcome::default();
    assert!(
        guard_row(
            &unverified,
            &state(),
            &pair_task(Status::InProgress),
            &mut out
        )
        .await
    );
    assert_eq!(
        (out.classes_conflict, out.actions_failed),
        (1, 0),
        "неподтверждённая парковка — счётчик классов, не отказ"
    );
}

#[test]
fn applies_needs_pair_on_active_stage() {
    assert!(applies(&pair_task(Status::InProgress)));
    assert!(!applies(&pair_task(Status::NeedsAttention)));
    assert!(!applies(&pair_task(Status::UserReview)));
}

#[test]
fn pair_is_guarded_only_on_active_stages() {
    // Контракт условия гарда — «активная стадия» (реестр #1933), а не
    // конкретный In Progress: пару можно выставить на любой строке, где
    // тик ведёт работу. Таблица всей шкалы статусов: сужение условия до
    // одного статуса иначе прошло бы мимо всех тестов.
    for status in [
        Status::Design,
        Status::ReviewPlan,
        Status::InProgress,
        Status::ReviewResult,
        Status::Testing,
        Status::ReviewTesting,
    ] {
        assert!(
            applies(&pair_task(status)),
            "активная стадия {status:?}: пара гардится"
        );
    }
    for status in [
        Status::Draft,
        Status::Analys,
        Status::ReviewAnalys,
        Status::Todo,
        Status::UserReview,
        Status::NeedsAttention,
        Status::Wait,
        Status::Done,
        Status::Deleted,
        Status::Empty,
    ] {
        assert!(
            !applies(&pair_task(status)),
            "вне активной стадии {status:?}: тик строку не трогает"
        );
    }
}

//! Гард классовой пары `Direct`+`FactTrack` в тике (#1933): точка
//! вставки до выхода «статус не менялся», парковка с объяснением,
//! наблюдение без записей.

use super::fixtures::*;
use super::harness::fake_sessions;
use super::kit::{FakeBoard, MemState};
use super::*;
use std::sync::atomic::AtomicBool;

fn board_with(task: Task) -> Arc<FakeBoard> {
    Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    })
}

fn pair(row: Task) -> Task {
    let mut row = row;
    row.set_direct(true);
    row.set_fact_track(true);
    row
}

/// Пара на живой строке In Progress: объяснение одним комментом,
/// парковка в Needs attention, спавна нет.
#[tokio::test]
async fn pair_rows_are_parked_with_one_explanation() {
    let board = board_with(pair(dev_task(41, "ses_pair")));
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.classes_conflict, 1, "счётчик парковки пары");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#41=NeedsAttention"),
        "строка припаркована: {log:?}"
    );
    let comments: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("comment#41="))
        .collect();
    assert_eq!(comments.len(), 1, "ровно одно объяснение: {log:?}");
    assert!(
        comments[0].contains("FactTrack") && comments[0].contains("In Progress"),
        "объяснение называет флаги и рецепт: {}",
        comments[0]
    );
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавна нет");
}

/// Точка вставки: гард стоит до выхода «статус не менялся». Первый тик
/// запоминает статус без пары, пара появляется при том же статусе —
/// второй тик обязан запарковать строку.
#[tokio::test]
async fn pair_seen_even_when_status_is_unchanged() {
    let board = board_with(dev_task(42, "ses_unchanged"));
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let first = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(first.classes_conflict, 0, "пары нет — тик обычный");
    {
        let mut rows = board.rows.lock().unwrap();
        rows[0].set_direct(true);
        rows[0].set_fact_track(true);
    }
    let second = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        second.classes_conflict, 1,
        "пара замечена без смены статуса"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#42=NeedsAttention"),
        "{log:?}"
    );
}

/// Observe-режим ничего не пишет: ни комментария, ни статуса.
#[tokio::test]
async fn observe_mode_does_not_touch_the_pair_row() {
    let board = board_with(pair(dev_task(43, "ses_observe")));
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Observe, 7)).await.unwrap();

    assert_eq!(out.classes_conflict, 0);
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#43=")),
        "observe не комментирует: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l == "status#43=NeedsAttention"),
        "observe не паркует: {log:?}"
    );
}

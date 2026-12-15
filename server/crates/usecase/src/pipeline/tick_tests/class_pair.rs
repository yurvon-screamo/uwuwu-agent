//! Гард классовой пары `Direct` + укороченная глубина в тике (#1933,
//! #2163): точка
//! вставки до выхода «статус не менялся», парковка с объяснением,
//! наблюдение без записей.

use super::fixtures::*;
use super::harness::fake_sessions;
use super::kit::{FakeBoard, MemState};
use super::*;
use std::sync::atomic::AtomicBool;

fn board_with(task: Task) -> Arc<FakeBoard> {
    board_with_comments(task, Vec::new())
}

/// Доска с комментами строки: будильник — наблюдаемый эффект обычного
/// пути. Различает «строка снята с тика» и «строка обслужена» — то, что
/// счётчики гарда не различают.
fn board_with_comments(task: Task, comments: Vec<CommentRef>) -> Arc<FakeBoard> {
    Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task]),
        log: Mutex::default(),
        comments,
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    })
}

fn pair(row: Task) -> Task {
    let mut row = row;
    row.set_direct(true);
    row.set_depth(uwuwu_domain::Depth::Fast);
    row
}

/// Пара на живой строке In Progress: объяснение одним комментом,
/// парковка в Needs attention. «Строку не ведёт тик» здесь не
/// утверждается: direct-строку тик не спавнит никогда (`decide`),
/// ассерт спавна был бы мёртвым — эффект доказан будильниковыми
/// тестами ниже.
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
        comments[0].contains("`Depth=full`")
            && comments[0].contains("`Direct`")
            && comments[0].contains("In Progress"),
        "объяснение называет поле глубины, direct и рецепт: {}",
        comments[0]
    );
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
        rows[0].set_depth(uwuwu_domain::Depth::Fast);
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

/// Отказ объяснения на уровне тика: строка НЕ снимается с тика (иначе
/// пара замерзала бы без объяснения), парковки нет, отказ посчитан.
/// Следующий тик с живым комментом объясняет и паркует — ретрай.
#[tokio::test]
async fn comment_failure_does_not_freeze_the_pair_row() {
    let board = board_with(pair(dev_task(44, "ses_comment_fail")));
    board.comment_fails.store(true, Ordering::Relaxed);
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.classes_conflict, 0, "парковки не было");
    assert_eq!(out.actions_failed, 1, "отказ объяснения посчитан");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.starts_with("comment#44=")),
            "коммент не доставлен: {log:?}"
        );
        assert!(
            !log.iter().any(|l| l == "status#44=NeedsAttention"),
            "без объяснения не паркуем: {log:?}"
        );
    }

    // Ретрай: коммент ожил — следующий тик объясняет и паркует.
    board.comment_fails.store(false, Ordering::Relaxed);
    let retry = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(retry.classes_conflict, 1, "ретрай объяснения и парковки");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("comment#44=")),
        "объяснение доставлено: {log:?}"
    );
}

/// Отказ статус-записи на уровне тика: строка снята с тика до успеха
/// парковки, объяснение одно (маркер держит), следующий тик только
/// повторяет парковку.
#[tokio::test]
async fn park_failure_skips_the_row_and_keeps_one_explanation() {
    let board = board_with(pair(dev_task(45, "ses_park_fail")));
    board.status_fails.store(true, Ordering::Relaxed);
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!((out.classes_conflict, out.actions_failed), (0, 1));

    let retry = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        (retry.classes_conflict, retry.actions_failed),
        (0, 1),
        "второй тик повторяет парковку и снова считает отказ"
    );

    let log = board.log.lock().unwrap();
    let comments = log.iter().filter(|l| l.starts_with("comment#45=")).count();
    assert_eq!(comments, 1, "второго объяснения нет: {log:?}");
    assert!(
        !log.iter().any(|l| l == "status#45=NeedsAttention"),
        "статус не записан: {log:?}"
    );
}

/// Одиночная укороченная глубина — легальная форма после среза A: тик её
/// не гардит (ни объяснения, ни парковки), строка обслуживается обычным путём.
#[tokio::test]
async fn single_short_depth_row_is_not_guarded() {
    let mut row = dev_task(46, "ses_fact_only");
    row.set_depth(uwuwu_domain::Depth::Fast);
    let board = board_with(row);
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!((out.classes_conflict, out.actions_failed), (0, 0));
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#46=")),
        "одиночная укороченная глубина не объясняется: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l == "status#46=NeedsAttention"),
        "одиночная укороченная глубина не паркуется: {log:?}"
    );
}

/// Свежий комментарий владельца — вход будильника (как в wake-сценах).
fn owner_comment() -> Vec<CommentRef> {
    vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "c-pair".into(),
        created_ms: 3000,
        database_id: None,
        body: "владелец: продолжай".into(),
    }]
}

/// Припаркованная строка тиком не ведётся: будильник не доставлен.
/// Мутация «потерять `return Skip`» этот тест роняет — счётчики гарда
/// и отсутствие спавна её не различают.
#[tokio::test]
async fn parked_row_is_not_served_by_the_tick() {
    let board = board_with_comments(pair(dev_task(47, "ses_parked_wake")), owner_comment());
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.classes_conflict, 1, "строка припаркована");
    assert_eq!(out.wakeups, 0, "припаркованная строка снята с тика");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts.is_empty(),
        "будильник по припаркованной строке не доставлен: {prompts:?}"
    );
}

/// Отказ объяснения строку не снимает: обычный путь обслуживает её —
/// будильник доставляется (фриза нет). Мутация `ExplainFailed → true`
/// этот тест роняет.
#[tokio::test]
async fn comment_failure_leaves_the_row_to_the_normal_path() {
    let board = board_with_comments(pair(dev_task(48, "ses_explain_fail")), owner_comment());
    board.comment_fails.store(true, Ordering::Relaxed);
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.actions_failed, 1, "отказ объяснения посчитан");
    assert_eq!(out.wakeups, 1, "строка обслужена обычным путём");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts.iter().any(|p| p.starts_with("ses_explain_fail|")),
        "будильник доставлен: {prompts:?}"
    );
}

/// Отказ парковки строку снимает до успеха записи: тик её не ведёт.
/// Мутация `ParkFailed → false` этот тест роняет.
#[tokio::test]
async fn park_failure_keeps_the_row_off_the_tick() {
    let board = board_with_comments(pair(dev_task(49, "ses_park_fail_wake")), owner_comment());
    board.status_fails.store(true, Ordering::Relaxed);
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let u = tick_over(board.clone(), sessions.clone(), Arc::new(MemState::empty()));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.actions_failed, 1, "отказ парковки посчитан");
    assert_eq!(out.wakeups, 0, "строка снята с тика до успеха парковки");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts.is_empty(),
        "будильника по неприпаркованной строке нет: {prompts:?}"
    );
}

/// Путь владельца для пары (срез B, #1933): эпизод объяснения живёт ровно
/// до ухода строки из активной стадии. Пара на живой строке → парковка и
/// одно объяснение; тик вне активной стадии закрывает эпизод (маркер снят,
/// строка — мяч владельца, тик её не трогает); возврат строки в работу с
/// той же парой — новый эпизод и новое объяснение: без этого владелец
/// получил бы повторную парковку без причины. Мутация «сброс маркера только
/// когда снята пара, а не когда строка вне стадии» роняет этот тест.
#[tokio::test]
async fn pair_episode_reopens_after_the_row_leaves_and_returns() {
    let board = board_with(pair(dev_task(50, "ses_owner_return")));
    let sessions = Arc::new(fake_sessions(Some(1000), true));
    let state = Arc::new(MemState::empty());
    let u = tick_over(board.clone(), sessions.clone(), state.clone());

    // Эпизод 1: пара на живой строке — объяснение и парковка.
    let first = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(first.classes_conflict, 1, "первый эпизод — парковка пары");
    assert!(
        state.class_conflict_explained("stand", 50),
        "объяснение эпизода записано"
    );

    // Строка ушла из активной стадии (парковка доехала до доски) — эпизод
    // закрыт: маркер снят, тик строку не трогает.
    board.rows.lock().unwrap()[0].set_status_from_carrier(Status::NeedsAttention);
    let owner = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(owner.classes_conflict, 0, "мяч владельца — не гардится");
    assert!(
        !state.class_conflict_explained("stand", 50),
        "уход из активной стадии закрыл эпизод"
    );
    {
        let log = board.log.lock().unwrap();
        let comments = log.iter().filter(|l| l.starts_with("comment#50=")).count();
        assert_eq!(comments, 1, "второго комментария на уходе нет: {log:?}");
    }

    // Владелец вернул строку в работу с той же парой — новый эпизод.
    board.rows.lock().unwrap()[0].set_status_from_carrier(Status::InProgress);
    let back = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        back.classes_conflict, 1,
        "возврат — парковка нового эпизода"
    );

    let log = board.log.lock().unwrap();
    let comments: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("comment#50="))
        .collect();
    assert_eq!(
        comments.len(),
        2,
        "новый эпизод объяснён: оставлять повторную парковку без причины нельзя: {log:?}"
    );
    let parks = log
        .iter()
        .filter(|l| *l == "status#50=NeedsAttention")
        .count();
    assert_eq!(parks, 2, "парковка каждого эпизода: {log:?}");
}

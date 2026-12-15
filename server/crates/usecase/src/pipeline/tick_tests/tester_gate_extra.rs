//! Дополнительные пины гейта повторного тестирования (#2526):
//! fresh-спавн при мёртвой сессии тестера, отказ `set_status`
//! на удержании и на парковке, коммиты тестера внутри раунда.
//! Хелперы — общие с `tester_gate` (один источник фикстур, #2526 delta).
use super::tester_gate::{fs, fx, gate_digests, logged, replace_row, seeded, set_head, tester_row};
use super::*;

#[tokio::test]
async fn fresh_spawn_arm_gated_on_unchanged_head_and_new_head_spawns() {
    // Arrange: fail записан на head-x, живой сессии тестера нет —
    // повторный ход шёл бы свежим спавном, а не re-entry wake.
    let state = seeded(77, Status::InProgress, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![task(77, Status::Testing)], state.clone());
    set_head(&prs, Some("head-x"));

    // Act: вход в Testing на том же HEAD.
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: ни спавна, ни wake; строка возвращена в In Progress.
    assert_eq!(
        (out.wakeups, out.spawns_done),
        (0, 0),
        "fresh-спавн на неизменном HEAD запрещён"
    );
    assert_eq!(fs(&state, 77), Some(("head-x".into(), 1)));
    replace_row(&board, task(77, Status::Testing));
    set_head(&prs, Some("head-y"));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "новый HEAD — обычный свежий спавн");
    assert_eq!(fs(&state, 77), Some(("head-y".into(), 0)));
}

#[tokio::test]
async fn hold_set_status_failure_keeps_counter_and_next_tick_retries() {
    // Arrange: вход на неизменном HEAD, запись статуса недоступна.
    let state = seeded(78, Status::InProgress, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![tester_row(78)], state.clone());
    set_head(&prs, Some("head-x"));
    board.status_fails.store(true, Ordering::Relaxed);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: счётчик не инкрементирован, дайджеста нет, вход не продвинут.
    assert_eq!(fs(&state, 78), Some(("head-x".into(), 0)), "счётчик стоит");
    assert_eq!(gate_digests(&board, 78), 0);
    assert_eq!(out.wakeups, 0);
    assert_eq!(
        state.last_seen_status("B", 78),
        Some(Status::InProgress),
        "last_seen не продвинут — следующий тик видит вход заново"
    );
    board.status_fails.store(false, Ordering::Relaxed);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 78),
        Some(("head-x".into(), 1)),
        "повторный тик удерживает с первого раза"
    );
    assert_eq!(gate_digests(&board, 78), 1);
}

#[tokio::test]
async fn park_set_status_failure_keeps_state_and_next_tick_parks() {
    // Arrange: второй вход на том же HEAD (holds=1) — точка парковки,
    // запись статуса недоступна.
    let state = seeded(80, Status::InProgress, Some(("head-x", 1)));
    let (u, board, _s, prs) = fx(vec![tester_row(80)], state.clone());
    set_head(&prs, Some("head-x"));
    board.status_fails.store(true, Ordering::Relaxed);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: fail-состояние сохранено целиком, last_seen не продвинут,
    // дайджеста нет, хода тестера нет.
    assert_eq!(
        fs(&state, 80),
        Some(("head-x".into(), 1)),
        "упавшая парковка состояние не очищает"
    );
    assert_eq!(gate_digests(&board, 80), 0);
    assert_eq!(out.wakeups, 0);
    assert_eq!(
        state.last_seen_status("B", 80),
        Some(Status::InProgress),
        "last_seen не продвинут — следующий тик видит вход заново"
    );
    board.status_fails.store(false, Ordering::Relaxed);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        logged(&board, "status#80=NeedsAttention"),
        "повторный тик паркует строку"
    );
    assert_eq!(fs(&state, 80), None, "парковка очищает состояние");
    assert_eq!(gate_digests(&board, 80), 1);
}

#[tokio::test]
async fn tester_commits_during_round_fail_record_covers_final_head() {
    // Arrange: базовая линия head-x со входа раунда; тестер закоммитил
    // head-y внутри раунда и вынес fail (Testing -> In Progress).
    let state = seeded(79, Status::Testing, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![task(79, Status::InProgress)], state.clone());
    set_head(&prs, Some("head-y"));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 79),
        Some(("head-y".into(), 0)),
        "fail-запись берёт финальный HEAD, а не базовую линию"
    );

    // Act: повторный вход на head-y.
    replace_row(&board, tester_row(79));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: удержание на финальном HEAD.
    assert_eq!(out.wakeups, 0, "вход на финальном HEAD удержан");
    assert_eq!(fs(&state, 79), Some(("head-y".into(), 1)));
}

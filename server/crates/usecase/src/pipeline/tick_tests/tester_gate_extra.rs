//! Дополнительные пины гейта повторного тестирования (#2526):
//! fresh-спавн при мёртвой сессии тестера, отказ `set_status`
//! на удержании, коммиты тестера внутри раунда.
use super::*;

fn trow(n: u64) -> Task {
    let mut t = task(n, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_gate_extra").unwrap(),
    );
    t.apply_fields(f);
    t
}
fn replace(board: &FakeBoard, t: Task) {
    let mut rows = board.rows.lock().unwrap();
    rows.clear();
    rows.push(t);
}
fn head(prs: &FakePrs, h: &str) {
    *prs.head_sha.lock().unwrap() = Some(h.to_string());
}
fn seeded(n: u64, prev: Status, st: Option<(&str, u32)>) -> Arc<MemState> {
    let s = Arc::new(MemState(Mutex::default()));
    if let Some((h, holds)) = st {
        s.set_tester_fail_state("B", n, Some((h.into(), holds)));
    }
    s.0.lock().unwrap().statuses.push((n, prev));
    s
}
fn fx(
    rows: Vec<Task>,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fixture_usecase(rows, vec![], state, Arc::new(FixedClock), fake)
}
fn fs(s: &MemState, n: u64) -> Option<(String, u32)> {
    s.tester_fail_state("B", n)
}
fn digests(board: &FakeBoard, n: u64) -> usize {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with(&format!("comment#{n}=")) && l.contains("Tester gate"))
        .count()
}

#[tokio::test]
async fn fresh_spawn_arm_gated_on_unchanged_head_and_new_head_spawns() {
    // Arrange: fail записан на head-x, живой сессии тестера нет —
    // повторный ход шёл бы свежим спавном, а не re-entry wake.
    let state = seeded(77, Status::InProgress, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![task(77, Status::Testing)], state.clone());
    head(&prs, "head-x");

    // Act: вход в Testing на том же HEAD.
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: ни спавна, ни wake; строка возвращена в In Progress.
    assert_eq!(
        (out.wakeups, out.spawns_done),
        (0, 0),
        "fresh-спавн на неизменном HEAD запрещён"
    );
    assert_eq!(fs(&state, 77), Some(("head-x".into(), 1)));
    replace(&board, task(77, Status::Testing));
    head(&prs, "head-y");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "новый HEAD — обычный свежий спавн");
    assert_eq!(fs(&state, 77), Some(("head-y".into(), 0)));
}

#[tokio::test]
async fn hold_set_status_failure_keeps_counter_and_next_tick_retries() {
    // Arrange: вход на неизменном HEAD, запись статуса недоступна.
    let state = seeded(78, Status::InProgress, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![trow(78)], state.clone());
    head(&prs, "head-x");
    board.status_fails.store(true, Ordering::Relaxed);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: счётчик не инкрементирован, дайджеста нет, вход не продвинут.
    assert_eq!(fs(&state, 78), Some(("head-x".into(), 0)), "счётчик стоит");
    assert_eq!(digests(&board, 78), 0);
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
    assert_eq!(digests(&board, 78), 1);
}

#[tokio::test]
async fn tester_commits_during_round_fail_record_covers_final_head() {
    // Arrange: базовая линия head-x со входа раунда; тестер закоммитил
    // head-y внутри раунда и вынес fail (Testing -> In Progress).
    let state = seeded(79, Status::Testing, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![task(79, Status::InProgress)], state.clone());
    head(&prs, "head-y");
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 79),
        Some(("head-y".into(), 0)),
        "fail-запись берёт финальный HEAD, а не базовую линию"
    );

    // Act: повторный вход на head-y.
    replace(&board, trow(79));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert: удержание на финальном HEAD.
    assert_eq!(out.wakeups, 0, "вход на финальном HEAD удержан");
    assert_eq!(fs(&state, 79), Some(("head-y".into(), 1)));
}

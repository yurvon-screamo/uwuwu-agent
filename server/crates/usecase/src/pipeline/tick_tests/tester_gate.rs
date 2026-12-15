//! Гейт повторного тестирования (#2526).
use super::*;
pub(super) fn tester_row(n: u64) -> Task {
    let mut t = task(n, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_gate").unwrap(),
    );
    t.apply_fields(f);
    t
}
pub(super) fn replace_row(board: &FakeBoard, t: Task) {
    let mut rows = board.rows.lock().unwrap();
    rows.clear();
    rows.push(t);
}
pub(super) fn set_head(prs: &FakePrs, head: Option<&str>) {
    *prs.head_sha.lock().unwrap() = head.map(str::to_string);
}
pub(super) fn gate_digests(board: &FakeBoard, n: u64) -> usize {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with(&format!("comment#{n}=")) && l.contains("Tester gate"))
        .count()
}
pub(super) fn logged(board: &FakeBoard, needle: &str) -> bool {
    board.log.lock().unwrap().iter().any(|l| l == needle)
}
pub(super) fn seeded(n: u64, prev: Status, state: Option<(&str, u32)>) -> Arc<MemState> {
    let s = Arc::new(MemState(Mutex::default()));
    if let Some((head, holds)) = state {
        s.set_tester_fail_state("B", n, Some((head.into(), holds)));
    }
    s.0.lock().unwrap().statuses.push((n, prev));
    s
}
pub(super) fn fx(
    rows: Vec<Task>,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fixture_usecase(rows, vec![], state, Arc::new(FixedClock), fake)
}
pub(super) fn fs(s: &MemState, n: u64) -> Option<(String, u32)> {
    s.tester_fail_state("B", n)
}
#[tokio::test]
async fn fail_then_no_delta_held_then_parked() {
    let state = seeded(70, Status::Testing, None);
    let (u, board, sessions, prs) = fx(vec![task(70, Status::InProgress)], state.clone());
    set_head(&prs, Some("head-x"));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(fs(&state, 70), Some(("head-x".into(), 0)), "fail-запись");
    replace_row(&board, tester_row(70));
    let prompts = sessions.prompts.lock().unwrap().len();
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        (out.wakeups, out.spawns_done),
        (0, 0),
        "без дельты — ни wake, ни спавна"
    );
    assert_eq!(sessions.prompts.lock().unwrap().len(), prompts);
    assert!(
        logged(&board, "status#70=InProgress"),
        "удержание → In Progress"
    );
    assert_eq!(fs(&state, 70), Some(("head-x".into(), 1)));
    assert_eq!(gate_digests(&board, 70), 1);
    assert!(!state.round_reentry_pending("B", 70), "маркер не ставится");
    replace_row(&board, tester_row(70));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        logged(&board, "status#70=NeedsAttention"),
        "второй вход — парковка"
    );
    assert_eq!(fs(&state, 70), None, "парковка очищает состояние");
    assert_eq!(gate_digests(&board, 70), 2);
    replace_row(&board, tester_row(70));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "после парковки обычный ход");
    assert_eq!(gate_digests(&board, 70), 2, "дайджесты не плодятся");
}
#[tokio::test]
async fn canonical_route_gated_new_delta_allowed() {
    // ReviewResult → Testing (канонический маршрут): fail-HEAD жив.
    let state = seeded(71, Status::ReviewResult, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![tester_row(71)], state.clone());
    set_head(&prs, Some("head-x"));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "тот же HEAD — удержание");
    assert!(logged(&board, "status#71=InProgress"));
    assert_eq!(fs(&state, 71), Some(("head-x".into(), 1)));
    state.set_tester_fail_state("B", 71, Some(("head-x".into(), 1)));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((71, Status::ReviewResult));
    replace_row(&board, tester_row(71));
    set_head(&prs, Some("head-y"));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "новый HEAD — допуск");
    assert_eq!(fs(&state, 71), Some(("head-y".into(), 0)));
}
#[tokio::test]
async fn err_chain_resets_holds_on_fail_record() {
    let state = seeded(74, Status::InProgress, Some(("head-x", 0)));
    let (u, board, _s, prs) = fx(vec![tester_row(74)], state.clone());
    set_head(&prs, Some("head-x"));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 74),
        Some(("head-x".into(), 1)),
        "удержание №1 на X"
    );
    prs.probe_fails.store(true, Ordering::SeqCst);
    replace_row(&board, tester_row(74));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "Err — fail-open допуск");
    assert_eq!(
        fs(&state, 74),
        Some(("head-x".into(), 1)),
        "Err состояние не трогает"
    );
    prs.probe_fails.store(false, Ordering::SeqCst);
    set_head(&prs, Some("head-y"));
    replace_row(&board, task(74, Status::InProgress));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 74),
        Some(("head-y".into(), 0)),
        "fail-запись сбросила счётчик"
    );
    replace_row(&board, tester_row(74));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "вход удержан");
    assert!(
        !logged(&board, "status#74=NeedsAttention"),
        "удержание №1, не парковка"
    );
    assert_eq!(fs(&state, 74), Some(("head-y".into(), 1)));
}
#[tokio::test]
async fn exemptions_baseline_and_fail_open() {
    let state = seeded(73, Status::InProgress, None);
    let (u, board, _s, prs) = fx(vec![tester_row(73)], state.clone());
    set_head(&prs, Some("head-x"));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "первый цикл обычным путём");
    assert_eq!(fs(&state, 73), Some(("head-x".into(), 0)), "базовая линия");
    state.set_tester_fail_state("B", 75, Some(("head-x".into(), 1)));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((75, Status::ReviewTesting));
    replace_row(&board, tester_row(75));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "ReviewTesting-вход не гейтится");
    assert_eq!(fs(&state, 75), Some(("head-x".into(), 1)));
    replace_row(&board, task(75, Status::ReviewTesting));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(fs(&state, 75), None, "pass очистил состояние");
    state.set_tester_fail_state("B", 76, Some(("head-x".into(), 1)));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((76, Status::InProgress));
    replace_row(&board, tester_row(76));
    set_head(&prs, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "None — fail-open");
    assert_eq!(fs(&state, 76), Some(("head-x".into(), 1)));
    prs.probe_fails.store(true, Ordering::SeqCst);
    replace_row(&board, task(76, Status::InProgress));
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        fs(&state, 76),
        Some(("head-x".into(), 1)),
        "Err-запись пропущена"
    );
}

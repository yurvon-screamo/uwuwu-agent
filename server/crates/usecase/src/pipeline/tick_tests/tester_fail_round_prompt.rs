//! Тестерский пин раунд-промпта ревью-слота (#2687 срез 4): при
//! выставленном fail-состоянии строки промпт ревьюера указателя на
//! вердикт тестера в канале test не несёт.

use super::*;

/// #2687 (срез 4): раунд-промпт ревью-слота — четвёртая точка указателя
/// спавна; признак true только для Slot::Dev, поэтому ревьюер при
/// fail-состоянии строки получает раунд-промпт без «Tester-fail cycle»
/// (иначе раунд-промпт посылал бы ревьюера за вердиктом в невидимый
/// ему по US-30 канал test).
#[tokio::test]
async fn review_round_prompt_with_tester_fail_state_has_no_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_round_reentry_pending("B", 480);
    state.set_tester_fail_state("B", 480, Some(("head480".into(), 0)));
    let mut t = task(480, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_480").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((480, Status::ReviewResult));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, fake, state.clone());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "раунд-промпт доставлен по маркеру");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка: {prompts:?}");
    assert!(
        prompts[0].contains("Task #480"),
        "спавн-промпт стадии ревью: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("Tester-fail cycle"),
        "указатель спавна ревью-слоту не печатается (#2687): {prompts:?}"
    );
}

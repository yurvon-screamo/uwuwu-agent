//! Фолбэк 429: удержание до TTL и отказ уже на фолбэке (#2786).

use super::rate_limit::*;
use super::*;
use crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS;

/// #2786: фолбэк держится до TTL (цель актуализации — фолбэк), после
/// TTL тик пробует вернуть основную модель.
#[tokio::test]
async fn journal_fallback_held_until_ttl_then_main_2786() {
    let clock = Arc::new(StepClock::new(2000));
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "flash-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        clock.clone(),
        sessions,
        flash_fallback_models(),
    );
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    *sessions.assistant_reply.lock().unwrap() = Some(success_reply(
        1600,
        uwuwu_domain::ModelRef::new("test", "common-model"),
    ));
    clock.set(2000 + 10_000);
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    let before = sessions
        .switched_models
        .lock()
        .unwrap()
        .last()
        .cloned()
        .unwrap_or_default();
    assert!(
        before.contains("test/common-model#high"),
        "внутри TTL цель актуализации — фолбэк: {before}"
    );
    clock.set(2000 + RATE_LIMIT_FALLBACK_TTL_MS + 1);
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    let after = sessions
        .switched_models
        .lock()
        .unwrap()
        .last()
        .cloned()
        .unwrap_or_default();
    assert!(
        after.contains("test/flash-model#high"),
        "после TTL цель актуализации — основная модель: {after}"
    );
}

/// #2786: отказ уже на фолбэк-модели — ход не лупим (нет switch/промпта
/// и нет возврата на основную, пока запись активна).
#[tokio::test]
async fn journal_rate_limit_on_fallback_does_not_loop_2786() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "common-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );
    for _ in 0..2 {
        let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.wakeups, 0, "промпта-продолжения нет");
    }
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "continuation на отказе фолбэка не уходит"
    );
    assert!(
        sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .all(|e| e.contains("test/common-model#high")),
        "возврата на основную модель нет"
    );
}

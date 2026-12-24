//! Позиция повтора посессионного дрима — по контенту (#2961): attach-клиент
//! UI двигает `time.updated` карточки без новых сообщения, прежняя метка
//! `UpTo(updated_ms)` перезаряжала дримера с пустой дельтой.

mod fan;

use super::*;
use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};

const MIN: u64 = 60_000;
/// Позиция прошлого дрима.
const T: u64 = DREAM_NOW - 40 * MIN;
/// Карточка после attach: idle-порог пройден, сообщений нет.
const CARD: u64 = DREAM_NOW - 31 * MIN;

/// Сцена: отдримленная сессия с карточкой `card`, живым носителем и
/// позицией контента `tail`.
fn scene(card: u64, tail: u64) -> (DreamerUseCase, Arc<MemState>, Arc<FakeSessions>) {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(T));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .content_pos
        .by_session
        .lock()
        .unwrap()
        .insert("ses_target".into(), tail);
    {
        let mut extra = sessions.extra.lock().unwrap();
        extra.push(crate::ports::SessionInfo {
            updated_ms: card,
            ..fake_session("ses_target", "developer", "succeeded", 700, false)
        });
        extra.push(fake_session(
            "ses_dream",
            "dreamer",
            "succeeded",
            9_000,
            false,
        ));
    }
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    (u, state, sessions)
}

#[tokio::test]
async fn dreamer_attach_without_messages_is_not_candidate() {
    let (u, _, sessions) = scene(CARD, T - 5 * MIN);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "attach без сообщений — не кандидат"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_new_message_after_dream_is_candidate() {
    let (u, _, sessions) = scene(CARD, T + 5 * MIN);
    assert_eq!(u.tick().await.unwrap(), 1, "новое сообщение после дрима");
    assert!(sessions.prompts.lock().unwrap()[0].starts_with("ses_dream|"));
}

#[tokio::test]
async fn dreamer_mark_records_content_position() {
    // Хвост позже карточки: метка равна хвосту.
    let (u, state, _) = scene(CARD, T + 30 * MIN);
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(T + 30 * MIN))
    );
    // Хвост раньше карточки: метка не ниже `updated_ms` — отстающая
    // карточка не получает по пробе за тик весь горизонт (ревью плана).
    let (u, state, _) = scene(CARD, T + 2 * MIN);
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(CARD))
    );
}

#[tokio::test]
async fn dreamer_final_pass_not_skipped_by_attach() {
    let (u, state, sessions) = scene(CARD, T - 5 * MIN);
    state.set_dreamer_final("ses_target", false, 0);
    let list: Vec<_> = sessions.extra.lock().unwrap().clone();
    assert!(
        u.session_final_pass(&list, true).await.unwrap(),
        "сверка финала идёт: носитель без строки шага 10 получает повтор"
    );
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn dreamer_activity_probe_failed_falls_back_to_updated_ms() {
    let (u, _, sessions) = scene(CARD, T - 5 * MIN);
    sessions
        .activity_fails_sessions
        .lock()
        .unwrap()
        .push("ses_target".into());
    let (guard, records) = trap_events();
    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "отказ пробы — прежнее поведение"
    );
    drop(guard);
    assert!(has_exact_field(
        &records.lock().unwrap(),
        "event",
        "dreamer.activity_probe_failed"
    ));
}

#[tokio::test]
async fn dreamer_old_mark_is_upper_bound() {
    // Метка прежней схемы: время рана. Ран идёт после idle-окна, поэтому
    // метка позже хвоста — ретро-рана на деплое нет.
    let (u, _, sessions) = scene(CARD, T - 31 * MIN);
    u.state.mark_dreamer("ses_target", DreamerMark::UpTo(CARD));
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_millisecond_tail_noise_is_not_revival() {
    // Карточка пишется раньше финального `idle`-сообщения: хвост новее
    // карточки метки seed на десятки миллисекунд — не возобновление.
    let (u, _, _) = scene(CARD, CARD + 50);
    u.state
        .mark_dreamer("ses_target", DreamerMark::UpTo(CARD - 1));
    assert_eq!(u.tick().await.unwrap(), 0, "шум хвоста в пределах запаса");
}

#[tokio::test]
async fn dreamer_quiet_card_makes_no_activity_probe() {
    let (u, _, sessions) = scene(T, T - 5 * MIN);
    let before = sessions.content_pos.probes.load(Ordering::SeqCst);
    assert_eq!(u.tick().await.unwrap(), 0);
    assert_eq!(
        sessions.content_pos.probes.load(Ordering::SeqCst),
        before,
        "карточка не новее метки — GET хвоста не нужен"
    );
}

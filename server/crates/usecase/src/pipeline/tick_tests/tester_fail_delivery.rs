//! Тестерские пины доставки fail-цикла тестера (#2687): правило B2,
//! метка канала в wakeup-промпте, граница рождения читателя и матрица
//! указателя спавна.

use super::*;

pub(super) fn cm(
    id: &str,
    channel: crate::ports::CommentChannel,
    ms: u64,
    body: &str,
) -> CommentRef {
    CommentRef {
        actor_kind: "agent".into(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: ms,
        body: body.into(),
    }
}

/// #2687 (B2): межпарное исключение Test → Dev живёт только в точке
/// wakeup-доставки; доменное правило US-30 не расширено.
#[test]
fn wakeup_delivery_rule_matrix_keeps_domain_visibility() {
    use crate::pipeline::actions::wakeup_delivers_to;
    use crate::ports::CommentChannel as C;

    assert!(
        !C::Test.visible_to_slot(Slot::Dev),
        "US-30: доменный visible_to_slot не расширен каналом Test"
    );
    assert!(
        !C::Dev.visible_to_slot(Slot::Test),
        "обратное направление — отдельная строка #2695"
    );
    for slot in Slot::ALL {
        for channel in C::ALL {
            let expected =
                channel.visible_to_slot(slot) || (slot == Slot::Dev && channel == C::Test);
            assert_eq!(
                wakeup_delivers_to(channel, slot),
                expected,
                "правило доставки {channel:?} → {slot:?}"
            );
        }
    }
    assert!(wakeup_delivers_to(C::Test, Slot::Dev));
    assert!(!wakeup_delivers_to(C::Analys, Slot::Dev));
}

/// #2687: межпарный вердикт тестера доставляется деву с меткой
/// `[channel test]`; комменты видимых каналов (Dev, User) метки не несут.
#[tokio::test]
async fn wakeup_marks_only_cross_pair_test_comment_with_channel() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 470, Slot::Dev, "ses_dev_470", "old-seen");
    state.mark_spawn("B", 470, Slot::Dev, 2000);
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(470, "ses_dev_470")],
        vec![
            cm(
                "old-seen",
                crate::ports::CommentChannel::System,
                1500,
                "старое",
            ),
            cm(
                "c-dev",
                crate::ports::CommentChannel::Dev,
                3000,
                "вердикт пары",
            ),
            cm(
                "c-test",
                crate::ports::CommentChannel::Test,
                4000,
                "вердикт тестера",
            ),
            cm(
                "c-user",
                crate::ports::CommentChannel::User,
                5000,
                "вопрос владельца",
            ),
        ],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "wakeup доставлен");
    let prompts = sessions.prompts.lock().unwrap();
    let wake = prompts
        .iter()
        .find(|p| p.contains("Wakeup"))
        .expect("wakeup-промпт");
    assert!(
        wake.contains("[channel test]\nвердикт тестера"),
        "метка только у межпарного коммента: {wake}"
    );
    assert!(
        !wake.contains("[channel dev]") && !wake.contains("[channel user]"),
        "видимые каналы без метки: {wake}"
    );
    assert!(
        wake.contains("вердикт пары") && wake.contains("вопрос владельца"),
        "{wake}"
    );
}

/// #2687: B2 не воскрешает вердикт, созданный до рождения читателя, —
/// срез рождения слота режет коммент как прежде.
#[tokio::test]
async fn pre_birth_tester_fail_comment_is_not_delivered_by_wakeup() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", 471, Slot::Dev, 5000);
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(471, "ses_dev_471")],
        vec![cm(
            "verdict-471",
            crate::ports::CommentChannel::Test,
            4000,
            "Статус: fail\nдо рождения",
        )],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "коммент до рождения слота не будит");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(prompts.is_empty(), "промпта нет: {prompts:?}");
}

/// #2687 (срез 4): указатель на вердикт тестера в spawn-промпте — только
/// слоту Dev при fail-состоянии строки; прочие слоты указателя не несут
/// даже при выставленном состоянии.
#[test]
fn spawn_verdict_pointer_rule_only_dev_with_fail_state() {
    use crate::pipeline::actions::{after_tester_fail, spawn_prompt};
    let board = board_plan();
    let task = task(473, Status::InProgress);
    for slot in [
        Slot::Design,
        Slot::Dev,
        Slot::PlanReview,
        Slot::ResultReview,
        Slot::Test,
        Slot::TestReview,
    ] {
        for fail_state in [None, Some(("head473".to_string(), 0u32))] {
            let hint = after_tester_fail(slot, fail_state.clone());
            let prompt = spawn_prompt(&board, &task, slot, "ses_pin", hint);
            let expected = slot == Slot::Dev && fail_state.is_some();
            assert_eq!(
                prompt.contains("Tester-fail cycle"),
                expected,
                "слот {slot:?}, fail_state={}: {prompt}",
                fail_state.is_some()
            );
        }
    }
}

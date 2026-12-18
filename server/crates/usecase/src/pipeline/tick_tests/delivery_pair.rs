//! Пины тестера #2695: межпарная доставка вердикта ревьюера (канал Dev)
//! слоту Test на входе в Testing — основной путь через тик и узость
//! исключения. Метку канала и чужие каналы пинит `delivery_pair_mark.rs`;
//! сам будильник/спавн — `wake.rs`/`reentry.rs`/`stage_carriers.rs`.

use super::*;

/// Короткий билдер сида: общий `comment_ref` из `fixtures.rs` (#2682)
/// с пустым штампом автора (тело вердикта ревьюера штампуется явно).
pub(super) fn mk(
    id: &str,
    channel: crate::ports::CommentChannel,
    ms: u64,
    body: &str,
) -> CommentRef {
    comment_ref(id, "", channel, ms, body)
}

pub(super) fn tester_task(number: u64, status: Status, slot: Slot, session: &str) -> Task {
    let mut t = task(number, status);
    let mut f = TaskFields::default();
    f.set_session(slot, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// #2695 (тестер): вход в Testing с открытым маркером re-entry и
/// непрочитанным вердиктом ревьюера (канал Dev) — тик доставляет ровно
/// один wakeup с телом вердикта и меткой `[channel dev]`, маркер гасится;
/// повторный тик молчит (re-entry не дублирует доставку). Мутация: снятие
/// клаузы Dev→Test в `wakeup_delivers_to` — пин красный (вердикт в промпт
/// не попадает).
#[tokio::test]
async fn reviewer_verdict_wakes_tester_once_on_pending_reentry_entry() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 2695, Slot::Test, 2000);
    state.set_last_comment_id_for("Задачи uwuwu", 2695, Slot::Test, "ses_tester_2695", "c0");
    // переход In Progress → Testing взводит маркер re-entry
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((2695, Status::InProgress));
    let t = tester_task(2695, Status::Testing, Slot::Test, "ses_tester_2695");
    let (u, sessions, _state) = wake_usecase(
        vec![t],
        vec![
            mk("c0", crate::ports::CommentChannel::Test, 1000, "свой хвост"),
            comment_ref(
                "c-verdict",
                "code-quality-reviewer",
                crate::ports::CommentChannel::Dev,
                3000,
                "reviewer verdict: request_changes",
            ),
        ],
        Some(1500),
        true,
        state.clone(),
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        out.wakeups, 1,
        "вердикт ревьюера доставлен на входе в Testing"
    );
    {
        let prompts = sessions.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 1, "ровно один промпт за вход: {prompts:?}");
        assert!(
            prompts[0].contains("Wakeup"),
            "хвост владеет входом — будильник: {prompts:?}"
        );
        assert!(
            prompts[0].contains("[channel dev]\nreviewer verdict: request_changes"),
            "тело вердикта с меткой канала в промпте: {prompts:?}"
        );
    }
    assert!(
        !state.round_reentry_pending("Задачи uwuwu", 2695),
        "маркер погашен wakeup-доставкой"
    );

    let out2 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "повторный тик не будит");
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        1,
        "второго промпта (re-entry дубль) нет"
    );
}

/// #2695 (тестер): исключение Dev→Test узкое — слот TestReview (ревью
/// тестирования) тем же вердиктом не будится. Мутация: расширение
/// предиката клаузы на `Slot::TestReview` — пин красный.
#[tokio::test]
async fn dev_verdict_is_not_delivered_to_test_review_slot() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 2695, Slot::TestReview, 2000);
    state.set_last_comment_id_for(
        "Задачи uwuwu",
        2695,
        Slot::TestReview,
        "ses_test_reviewer_2695",
        "c0",
    );
    // статус уже наблюдён — перехода нет, маркер раунд-промпта не взведён
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((2695, Status::ReviewTesting));
    let t = tester_task(
        2695,
        Status::ReviewTesting,
        Slot::TestReview,
        "ses_test_reviewer_2695",
    );
    let (u, sessions, _state) = wake_usecase(
        vec![t],
        vec![
            mk(
                "c0",
                crate::ports::CommentChannel::Test,
                1000,
                "старый хвост",
            ),
            mk(
                "c-verdict",
                crate::ports::CommentChannel::Dev,
                3000,
                "reviewer verdict: approve",
            ),
        ],
        Some(1500),
        true,
        state,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 0, "TestReview не будится вердиктом канала Dev");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "вердикт ревьюера в промпт TestReview не доставлен"
    );
}

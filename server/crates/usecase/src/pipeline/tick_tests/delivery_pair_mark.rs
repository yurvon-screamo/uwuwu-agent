//! Пины тестера #2695: границы межпарной доставки вердикта ревьюера —
//! чужие тестеру каналы не проходят исключение, а метка `[channel dev]`
//! ставится только межпарному комменту в смешанном хвосте.

use super::*;

fn mk(id: &str, channel: crate::ports::CommentChannel, ms: u64, body: &str) -> CommentRef {
    CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: ms,
        body: body.into(),
    }
}

fn tester_task(number: u64, status: Status, slot: Slot, session: &str) -> Task {
    let mut t = task(number, status);
    let mut f = TaskFields::default();
    f.set_session(slot, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// #2695 (тестер): чужие тестеру каналы Design и Analys исключение
/// не пропускает — живая сессия тестера молчит, в промпт ничего не едет.
/// Мутация: снятие условия `channel == Dev` в клаузе (или пропуск всех
/// каналов слоту Test) — пин красный.
#[tokio::test]
async fn foreign_design_and_analys_comments_do_not_wake_tester() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 2695, Slot::Test, 2000);
    state.set_last_comment_id_for("Задачи uwuwu", 2695, Slot::Test, "ses_tester_2695", "c0");
    // статус уже наблюдён — перехода нет, re-entry-маркер не взведён
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((2695, Status::Testing));
    let t = tester_task(2695, Status::Testing, Slot::Test, "ses_tester_2695");
    let (u, sessions, _state) = wake_usecase(
        vec![t],
        vec![
            mk("c0", crate::ports::CommentChannel::Test, 1000, "свой хвост"),
            mk(
                "c-design",
                crate::ports::CommentChannel::Design,
                3000,
                "чужой дизайнерский коммент",
            ),
            mk(
                "c-analys",
                crate::ports::CommentChannel::Analys,
                3500,
                "чужой аналитический коммент",
            ),
        ],
        Some(1500),
        true,
        state,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 0, "Design/Analys тестера не будят");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "чужие каналы в промпт тестера не едут"
    );
}

/// #2695 (тестер): в смешанном хвосте метка `[channel dev]` ставится
/// только межпарно доставленному комменту; тела своей пары (Test) и
/// пользовательского канала (User) идут без меток. Мутация: убрать
/// проверку `visible_to_slot` в `wakeup_comment_text` — пин красный.
#[tokio::test]
async fn wakeup_marks_only_foreign_dev_comment_in_mixed_tail() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 2695, Slot::Test, 2000);
    state.set_last_comment_id_for("Задачи uwuwu", 2695, Slot::Test, "ses_tester_2695", "c0");
    // статус уже наблюдён — перехода нет, re-entry-маркер не взведён
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((2695, Status::Testing));
    let t = tester_task(2695, Status::Testing, Slot::Test, "ses_tester_2695");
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
                "c-test",
                crate::ports::CommentChannel::Test,
                3000,
                "отчёт тестовой пары",
            ),
            mk(
                "c-user",
                crate::ports::CommentChannel::User,
                3200,
                "слово владельца",
            ),
            mk(
                "c-verdict",
                crate::ports::CommentChannel::Dev,
                3500,
                "reviewer verdict: approve",
            ),
        ],
        Some(1500),
        true,
        state,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 1, "смешанный хвост будит тестера");
    let prompts = sessions.prompts.lock().unwrap();
    let wake = prompts
        .iter()
        .find(|p| p.contains("Wakeup"))
        .expect("wakeup-промпт доставлен");
    assert!(wake.contains("отчёт тестовой пары"), "{wake}");
    assert!(wake.contains("слово владельца"), "{wake}");
    assert!(
        wake.contains("[channel dev]\nreviewer verdict: approve"),
        "вердикт ревьюера с меткой канала: {wake}"
    );
    assert!(
        !wake.contains("[channel test]"),
        "свой канал без метки: {wake}"
    );
    assert!(
        !wake.contains("[channel user]"),
        "пользовательский канал без метки: {wake}"
    );
}

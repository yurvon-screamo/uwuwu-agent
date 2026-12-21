//! Реэнтри-маркеры и раунд-промпты стадий ревью.

use super::*;

#[tokio::test]
async fn multi_round_reentry_never_escalates() {
    // Популярный кейс (инцидент #1046): строка ходит по кругу
    // In Progress → Ревью результата → (request_changes) → In Progress —
    // три круга доработки. Прогресс есть — луп-гвард не эскалирует.
    let state = Arc::new(MemState(Mutex::default()));
    let mut escalations = 0usize;
    for round in 0..3 {
        // между кругами проходит время > кулдауна слота (фейк-часы заморожены —
        // кулдаун иначе держал бы спавн круга: прод-семантика, #1163)
        state.0.lock().unwrap().spawn_ms.clear();

        // круг: спавн dev → результат (ReviewResult) → вердикт на доработку
        let (u1, _, sessions, _) = usecase_with_state(
            vec![task(20, Status::InProgress)],
            PrState::Missing,
            state.clone(),
        );
        let out = u1.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.spawns_done, 1, "круг {round}: dev-спавн");
        assert_eq!(out.attention_flagged, 0, "круг {round}: без эскалации");

        // ревью результата (свой слот)
        let mut t = task(20, Status::ReviewResult);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse(&format!("ses_round{round}")).unwrap(),
        );
        t.apply_fields(f);
        let (u2, _, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
        let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out2.attention_flagged, 0, "круг {round}: ревью чисто");
        escalations += out.attention_flagged + out2.attention_flagged;
        let _ = sessions;
    }
    assert_eq!(escalations, 0, "три круга доработки — ни одной эскалации");
}

#[tokio::test]
async fn stage_reentry_keeps_review_master_session_and_prompts_round() {
    // Канон мастер-сессий (#1626): re-entry в ревью-стадию при живой
    // сессии — та же сессия сохраняется (никакого fresh-eyes-спавна),
    // новый цикл доставляется в неё же: pending-маркер → wakeup-путь
    // несёт компакт и раунд-промпт одним тиком с переходом
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(30, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev").unwrap(),
    );
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_old_reviewer").unwrap(),
    );
    t.apply_fields(f);

    // прошлый тик видел In Progress → сейчас ReviewResult = переход
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((30, Status::InProgress));

    // ход сессии завершён (idle) — доставка раунд-промпта в этом же тике
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        usecase_with_sessions(vec![t], PrState::Missing, fake, state.clone());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#30=")),
        "живая мастер-сессия не снимается при re-entry: {log:?}"
    );
    assert_eq!(out.spawns_done, 0, "спавна нет — сессия та же");
    assert_eq!(out.wakeups, 1, "раунд-промпт доставлен wakeup-путём");
    let compacted = sessions.compacted.lock().unwrap();
    assert_eq!(
        compacted.as_slice(),
        ["ses_old_reviewer"],
        "компакт admitted в мастер-сессию перед новым циклом: {compacted:?}"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка: {prompts:?}");
    assert!(
        prompts[0].starts_with("ses_old_reviewer|"),
        "раунд-промпт уходит в ту же сессию: {prompts:?}"
    );
    assert!(
        prompts[0].contains("Task #30"),
        "промпт — спавн-промпт стадии: {prompts:?}"
    );
    assert!(
        !state.round_reentry_pending("B", 30),
        "маркер погашен доставкой"
    );
}

#[tokio::test]
async fn stage_reentry_dev_family_stays_silent() {
    // Дев-семья (Design/Dev): re-entry без разворота маркера — прежняя
    // семантика (живая едина, доставки wakeup-пути не получает промпт
    // перехода), #1626 меняет только ревью-слоты
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(34, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_live").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((34, Status::ReviewResult));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, fake, state);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#34=")),
        "живая дев-сессия не снимается: {log:?}"
    );
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "дев-семья без компактов перехода"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "дев-семья без раунд-промптов перехода"
    );
}

#[tokio::test]
async fn test_slot_reentry_keeps_master_session_and_delivers_delta_wake() {
    // Мастер-сессия тестера (#1607, срез 2а): повторный вход в Testing при
    // живой ячейке — сессия не снимается (никакого fresh-eyes-спавна),
    // вход доставляет re-entry wake с дельта-промптом; нативного компакта
    // нет — контекст прошлых раундов и есть ценность мастер-сессии.
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(60, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_live").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((60, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(FixedClock), fake);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#60=")),
        "живая сессия тестера не снимается при re-entry: {log:?}"
    );
    assert_eq!(out.spawns_done, 0, "спавна нет — сессия та же");
    assert_eq!(out.wakeups, 1, "re-entry wake доставлен");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка за вход: {prompts:?}");
    assert!(
        prompts[0].starts_with("ses_tester_live|"),
        "wake уходит в ту же сессию: {prompts:?}"
    );
    assert!(
        prompts[0].contains("Repeat testing round"),
        "промпт входа — дельта, не спавн-промпт стадии: {prompts:?}"
    );
    assert!(
        prompts[0].contains("owner_answer"),
        "#1619: re-entry тоже знает про ответ владельца: {prompts:?}"
    );
    // #2788: канон релея — фрагмент сервера и ветка (б), без пре-поста.
    assert!(
        prompts[0].contains("the server itself posts the reply verbatim")
            && prompts[0].contains("do not post your own copy")
            && prompts[0].contains("NOT relayed")
            && !prompts[0].contains("body/thread"),
        "#2788: re-entry потеряла канон релея: {prompts:?}"
    );
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "тестер без компакта на входе — контекст раундов живёт"
    );
    assert!(
        !state.round_reentry_pending("B", 60),
        "маркер погашен доставкой"
    );
}

/// #2399 ревью, переформулирован под #2695 (B2 симметрично #2687):
/// re-entry дельта тестера доставляет канал Dev (вердикт ревьюера —
/// предшественник входа в Testing) с меткой `[channel dev]`; тестовая
/// пара и пользовательский канал едут как прежде; канал Analys по-прежнему
/// отрезан. Прямой зов доставки: через тик эту ветку перехватывает
/// wakeup-владение входом.
#[tokio::test]
async fn test_reentry_delta_delivers_dev_verdict_and_filters_analys() {
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(62, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_live").unwrap(),
    );
    t.apply_fields(f);
    let mk = |id: &str, channel: crate::ports::CommentChannel, body: &str| CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: 5000,
        body: body.into(),
    };
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fake.activity_ms = Some(1000);
    let (u, _board, sessions, _) = fixture_usecase(
        vec![t.clone()],
        vec![
            mk(
                "r-test",
                crate::ports::CommentChannel::Test,
                "дельта тестовой пары",
            ),
            mk(
                "r-dev",
                crate::ports::CommentChannel::Dev,
                "вердикт ревьюера",
            ),
            mk(
                "r-user",
                crate::ports::CommentChannel::User,
                "слово владельца",
            ),
            mk(
                "r-analys",
                crate::ports::CommentChannel::Analys,
                "чужой коммент аналитики",
            ),
        ],
        state,
        Arc::new(FixedClock),
        fake,
    );
    let policy = plan(Mode::Live, 7).policy;
    let act = u
        .deliver_tester_reentry(&board_plan(), &t, "ses_tester_live", 0, policy)
        .await
        .expect("re-entry доставка");
    assert_eq!(
        act,
        crate::pipeline::actions::WakeAct::Woke,
        "re-entry wake доставлен"
    );
    let prompts = sessions.prompts.lock().unwrap();
    let delta = prompts
        .iter()
        .find(|p| p.contains("Repeat testing round"))
        .expect("re-entry промпт");
    assert!(delta.contains("дельта тестовой пары"), "{delta}");
    assert!(delta.contains("слово владельца"), "{delta}");
    assert!(delta.contains("вердикт ревьюера"), "{delta}");
    assert!(
        delta.contains("[channel dev]"),
        "вердикт ревьюера помечен каналом доставки (#2695): {delta}"
    );
    assert!(
        !delta.contains("чужой коммент аналитики"),
        "канал Analys тестеру по-прежнему отрезан: {delta}"
    );
}

#[tokio::test]
async fn test_slot_reentry_with_foreign_comments_wakeup_owns_entry() {
    // Вход с чужим хвостом (#1607, контракт C2): доставкой владеет wakeup —
    // вердикт едет обычным путём, re-entry wake молчит (ровно один промпт).
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(61, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_live").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((61, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "c1".into(),
        created_ms: 3000,
        database_id: None,
        body: "вердикт ревьювера: правь".into(),
    }];
    let (u, _, sessions, _) =
        fixture_usecase(vec![t], comments, state.clone(), Arc::new(FixedClock), fake);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "wakeup доставлен");
    assert_eq!(out.spawns_done, 0, "спавна нет — сессия та же");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "ровно один промпт за вход: {prompts:?}");
    assert!(
        prompts[0].contains("Wakeup"),
        "чужой хвост доставлен wakeup-путём: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("Repeat testing round"),
        "re-entry wake молчит при чужом хвосте: {prompts:?}"
    );
    assert!(
        !state.round_reentry_pending("B", 61),
        "маркер погашен wakeup-доставкой"
    );
}

#[tokio::test]
async fn test_slot_reentry_marker_open_skips_stall_pass() {
    // Открытый маркер (#1607, Low-2 р.4): сессия занята (re-entry ждёт
    // тика после ответа), тишина за порогом — сталл-пасс пропускается:
    // пинг «переведи статус» ложен для держателя входа. Контроль — та же
    // тишина без маркера: классический сталл-пинг стреляет.
    let build = |n: u64, prev: Status| {
        let state = Arc::new(MemState(Mutex::default()));
        let mut t = task(n, Status::Testing);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Test,
            uwuwu_domain::SessionRef::parse("ses_tester_live").unwrap(),
        );
        t.apply_fields(f);
        state.0.lock().unwrap().statuses.push((n, prev));
        let mut fake = FakeSessions::new();
        fake.activity_ms = Some(0);

        // занята: ни re-entry, ни wakeup не доставляют — маркер/тишина
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(LostClock), fake)
    };

    // маркер взведён переходом In Progress → Testing
    let (u, board, _, _) = build(62, Status::InProgress);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 0, "мягкого пина нет при открытом маркере");
    assert_eq!(
        out.stall_pings, 0,
        "классического пина нет при открытом маркере"
    );
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.starts_with("comment#62=")),
            "пинг-комментов нет при открытом маркере: {log:?}"
        );
    }

    // контроль: та же тишина без перехода (маркера нет) — сталл стреляет
    let (u2, board2, _, _) = build(63, Status::Testing);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out2.stall_pings, 1,
        "без маркера классический пинг стреляет"
    );
    assert!(
        board2
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#63=")),
        "контроль: пинг-коммент ушёл"
    );
}

#[tokio::test]
async fn test_reentry_held_when_cup_full_marker_persists() {
    // #1607 (тестер-пин): CUP-гейт deliver_tester_reentry — тот же контур,
    // что у будильника. Кап полон — дельта-промпт откладывается (Deferred),
    // компакт/промпт не выполняются, pending-маркер persists: доставка
    // ретраится на свободном тике, вход не теряется.
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(64, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_cup").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((64, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(FixedClock), fake);

    // чужой ход в полёте — единый кап занят
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_other_busy".into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            directory: String::new(),
            updated_ms: 0,
            outcome: String::new(),
            total_tokens: 0,
            busy: true,
        });
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "при полном капе компакт тестера не выполняется"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "при полном капе дельта-промпт не доставляется"
    );
    assert_eq!(out.wakeups, 0, "доставки нет");
    assert_eq!(out.wakeups_deferred, 1, "доставка отложена, не потеряна");
    assert!(
        state.round_reentry_pending("B", 64),
        "маркер persists — ретрай на свободном тике"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#64=")),
        "ячейка не снята — сессия та же"
    );
    assert_eq!(out.spawns_done, 0, "спавна нет");
}

#[tokio::test]
async fn test_reentry_delivered_on_empty_journal_with_marker() {
    // #1607 (тестер-пин): пустой журнал при открытом маркере — будить
    // нечем, вход доставляет re-entry wake с дельта-промптом (первая
    // ветка wakeup_if_fresh). Контроль: та же тишина без маркера —
    // тихий пропуск, никаких доставок (канон #1237).
    let build = |n: u64, prev: Status| {
        let state = Arc::new(MemState(Mutex::default()));
        let mut t = task(n, Status::Testing);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Test,
            uwuwu_domain::SessionRef::parse("ses_tester_empty").unwrap(),
        );
        t.apply_fields(f);
        state.0.lock().unwrap().statuses.push((n, prev));
        let mut fake = FakeSessions::new();
        fake.idle_reply = true;
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(FixedClock), fake)
    };

    // маркер открыт (переход In Progress → Testing прошлого тика) —
    // re-entry доставляется
    let (u, _, sessions, _) = build(65, Status::InProgress);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    {
        let prompts = sessions.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 1, "одна доставка за вход: {prompts:?}");
        assert!(
            prompts[0].starts_with("ses_tester_empty|"),
            "wake уходит в ту же сессию: {prompts:?}"
        );
        assert!(
            prompts[0].contains("Repeat testing round"),
            "пустой журнал при маркере — дельта-промпт, не спавн: {prompts:?}"
        );
    }
    assert_eq!(out.wakeups, 1, "re-entry доставлен");
    assert_eq!(out.spawns_done, 0, "спавна нет — сессия та же");

    // контроль: тот же раунд без перехода (маркера нет) — пустой журнал
    // молчит (вход уже доставлен спавн-промптом, будить нечем)
    let (u2, _, sessions2, _) = build(66, Status::Testing);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions2.prompts.lock().unwrap().is_empty(),
        "без маркера пустой журнал молчит"
    );
    assert_eq!(out2.wakeups, 0, "доставки нет без маркера");
}

#[tokio::test]
async fn test_reentry_delivered_when_tail_fully_own_echo() {
    // #1607 (тестер-пин): хвост целиком свой (self-эхо срезано, #1204)
    // при открытом маркере — будить нечем, вход доставляет re-entry wake.
    // Маркер гасится доставкой; seen не двигается (#1533: хвост ждёт
    // следующего держателя).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("own-echo", 10, None);
    state.set_last_comment_id_for("B", 67, Slot::Test, "ses_tester_echo", "old-seen");
    let mut t = task(67, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_echo").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((67, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fake.activity_ms = Some(5000);
    let (u, _, sessions, _) = fixture_usecase(
        vec![t],
        vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "old-seen".into(),
                created_ms: 1000,
                database_id: None,
                body: "старое".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "own-echo".into(),
                created_ms: 3000,
                database_id: None,
                body: "мой отчёт тестера".into(),
            },
        ],
        state.clone(),
        Arc::new(FixedClock),
        fake,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка за вход: {prompts:?}");
    assert!(
        prompts[0].contains("Repeat testing round"),
        "свой хвост — re-entry wake, не wakeup с эхом: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("мой отчёт"),
        "свой коммент не доставляется: {prompts:?}"
    );
    drop(prompts);
    assert_eq!(out.wakeups, 1, "re-entry доставлен");
    assert!(
        !state.round_reentry_pending("B", 67),
        "маркер погашен доставкой"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("old-seen"),
        "seen не двигается — хвост ждёт следующего держателя (#1533)"
    );
}

#[tokio::test]
async fn stall_pass_on_foreign_slot_not_suppressed_by_tester_marker() {
    // #1607 (тестер-пин, C2 р.2): маркер раунда переживает уход строки
    // из Testing (тестер так и не получил вход) — сталл-детект ЧУЖОЙ
    // стадии (Dev) давиться им не должен: пинг «переведи статус» адресован
    // деву и честен. Скоуп marker_stage (Test|review) — красная линия.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_round_reentry_pending("B", 68);
    let mut t = task(68, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_stall").unwrap(),
    );
    t.apply_fields(f);
    state.0.lock().unwrap().statuses.push((68, Status::Testing));
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    let (u, board, _, _) =
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(LostClock), fake);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_pings, 1,
        "открытый маркер тестера не давит сталл чужой стадии (Dev)"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#68=")),
        "пинг-коммент ушёл деву — маркер чужой стадии не скоупится"
    );
    assert!(
        state.round_reentry_pending("B", 68),
        "маркер не тронут сталлом чужой стадии — вход тестера ретраится"
    );
}

#[tokio::test]
async fn review_reentry_cycle_one_session_two_rounds() {
    // Приёмочный цикл (#1626): In Progress → ReviewResult → In Progress →
    // ReviewResult — ревьювер один, два раунд-промпта, ноль ревью-спавнов
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(37, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_cycle").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((37, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        usecase_with_sessions(vec![t], PrState::Missing, fake, state.clone());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "раунд 1 доставлен в ту же сессию");
    assert_eq!(out.spawns_done, 0, "раунд 1 без спавна");

    // request_changes: ревьювер вернул строку в работу — дев-стадия
    // без ячейки: спавн исполнителя (к ревьюверу отношения не имеет)
    board.rows.lock().unwrap().clear();
    board
        .rows
        .lock()
        .unwrap()
        .push(task(37, Status::InProgress));
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // дев готов — снова на ревью результата: та же сессия, второй промпт
    let mut t = task(37, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_cycle").unwrap(),
    );
    t.apply_fields(f);
    board.rows.lock().unwrap().clear();
    board.rows.lock().unwrap().push(t);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "раунд 2 доставлен в ту же сессию");
    assert_eq!(out.spawns_done, 0, "раунд 2 без спавна");
    let round_prompts = sessions
        .prompts
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.starts_with("ses_rev_cycle|"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        round_prompts.len(),
        2,
        "два раунд-промпта в одну сессию за цикл: {round_prompts:?}"
    );
    assert!(
        round_prompts.iter().all(|p| p.contains("Task #37")),
        "оба промпта — спавн-промпты стадии: {round_prompts:?}"
    );
    let compacted = sessions.compacted.lock().unwrap();
    assert_eq!(
        compacted.as_slice(),
        ["ses_rev_cycle", "ses_rev_cycle"],
        "детерминированный компакт на каждом re-entry: {compacted:?}"
    );
}

#[tokio::test]
async fn round_prompt_held_when_cup_full_marker_persists() {
    // #1626 срез 2 (тестер-пин): доставка раунд-промпта — тот же
    // CUP-контур, что у будильника. Кап полон — промпт откладывается
    // (Deferred), компакт не выполняется, pending-маркер persists:
    // доставка ретраится на свободном тике, цикл не теряется.
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(40, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_cup").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((40, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        usecase_with_sessions(vec![t], PrState::Missing, fake, state.clone());

    // чужой ход в полёте — единый кап занят
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_other_busy".into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            directory: String::new(),
            updated_ms: 0,
            outcome: String::new(),
            total_tokens: 0,
            busy: true,
        });
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "при полном капе компакт не выполняется"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "при полном капе раунд-промпт не доставляется"
    );
    assert_eq!(out.wakeups, 0, "доставки нет");
    assert_eq!(out.wakeups_deferred, 1, "доставка отложена, не потеряна");
    assert!(
        state.round_reentry_pending("B", 40),
        "маркер persists — ретрай на свободном тике"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#40=")),
        "ячейка не снята — сессия та же"
    );
    assert_eq!(out.spawns_done, 0, "спавна нет");
}

#[tokio::test]
async fn round_prompt_retries_from_marker_on_free_tick() {
    // #1626 срез 2 (тестер-пин): висячий pending-маркер (прошлый тик
    // упёрся в CUP/пик/занятость) доставляется следующим свободным
    // тиком без нового перехода — маркер переживает тик, повторный
    // компакт/промпт идут в ту же сессию, маркер гаснет доставкой.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_round_reentry_pending("B", 42);
    let mut t = task(42, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_retry").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((42, Status::ReviewResult));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, board, sessions, _) =
        usecase_with_sessions(vec![t], PrState::Missing, fake, state.clone());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "спавна нет — сессия та же");
    assert_eq!(out.wakeups, 1, "висячий маркер доставлен свободным тиком");
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_rev_retry"],
        "ретрай компактит ту же сессию"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка: {prompts:?}");
    assert!(
        prompts[0].starts_with("ses_rev_retry|"),
        "раунд-промпт уходит в ту же сессию: {prompts:?}"
    );
    assert!(
        !state.round_reentry_pending("B", 42),
        "маркер погашен доставкой"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#42=")),
        "ячейка не снята — сессия та же"
    );
}

#[tokio::test]
async fn round_prompt_waits_for_idle_session_marker_persists() {
    // #1626 срез 2 (тестер-пин): ход мастер-сессии в полёте — доставка
    // ждёт ответа (без компакта/промпта, маркер persists); тик не
    // падает и ячейку не трогает — следующий тик после ответа доставит.
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(41, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_busy").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((41, Status::InProgress));

    // idle_reply=false — ход в полёте (сессия не idle)
    let (u, board, sessions, _) = usecase_with_sessions(
        vec![t],
        PrState::Missing,
        FakeSessions::new(),
        state.clone(),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "занятую сессию не компактим"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "в занятую сессию промпт не доставляем"
    );
    assert_eq!(out.wakeups, 0, "доставки нет — ход в полёте");
    assert_eq!(out.spawns_done, 0, "спавна нет");
    assert!(
        state.round_reentry_pending("B", 41),
        "маркер persists — доставка после ответа сессии"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#41=")),
        "ячейка не снята — сессия та же"
    );
}

#[tokio::test]
async fn fresh_spawn_clears_pending_round_marker_no_double_delivery() {
    // #1626 срез 2 (тестер-пин): мёртвая мастер-ячейка снимается
    // переходом, спавн несёт промпт сам — висячий pending-маркер
    // гасится спавном, иначе свежая сессия получила бы чужой
    // раунд-промпт дублем.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_round_reentry_pending("B", 43);
    let mut t = task(43, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_dead").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((43, Status::InProgress));
    let (u, board, sessions, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_rev_dead".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("clear#43=")),
        "мёртвая ячейка снята: {log:?}"
    );
    assert_eq!(out.spawns_done, 1, "свежая сессия заспавнена");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "мёртвую сессию не компактим"
    );
    assert!(
        !state.round_reentry_pending("B", 43),
        "маркер погашен спавном — дубля раунд-промпта не будет"
    );
}

/// #1923: тот же инвариант на раунд-промпте мастер-сессии — живая сессия
/// ревьювера получает актуальную модель до спавн-промпта нового цикла.
#[tokio::test]
async fn round_prompt_actualizes_live_session_model() {
    let state = Arc::new(MemState(Mutex::default()));
    let t = task(37, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_cycle").unwrap(),
    );
    let mut t = t;
    t.apply_fields(f);
    let expected = crate::spawn_models::models_fixture()
        .for_agent_shifted(Agent::CodeQualityReviewer, t.complexity());
    let expected_target = format!("ses_rev_cycle|{}", model_label(&expected));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    let (u, _, sessions, _) =
        fixture_usecase(vec![t], vec![], state.clone(), Arc::new(FixedClock), fake);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 1, "раунд-промпт доставлен в ту же сессию");
    let switched = sessions.switched_models.lock().unwrap();
    assert!(
        switched.iter().any(|s| s == &expected_target),
        "раунд-промпт также актуализирует модель: {switched:?}"
    );
    let events = sessions.wake_events.lock().unwrap();
    let switch_at = events
        .iter()
        .position(|e| e.starts_with("switch-model|ses_rev_cycle"))
        .expect("смена модели перед раунд-промптом (#1923)");
    let prompt_at = events
        .iter()
        .position(|e| e.starts_with("prompt|ses_rev_cycle"))
        .expect("раунд-промпт доставлен");
    assert!(
        switch_at < prompt_at,
        "сначала switch-model, потом prompt: {events:?}"
    );
}

/// Отказ смены модели (ревью Low-3): промпт не шлётся, seen-маркер не
/// пишется — тот же контракт, что у отказа switch_agent (#1288); следующий
/// тик после восстановления доставляет коммент ровно один раз.
#[tokio::test]
async fn wakeup_model_switch_failure_holds_prompt_and_seen_marker() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(1, "ses_dev")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "владелец: продолжай".into(),
        }],
        Some(1000),
        true,
        state,
    );
    sessions.switch_model_fails.store(true, Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "отказ смены — без промпта"
    );
    assert!(
        state.last_seen_id().is_none(),
        "seen-маркер не пишется при отказе смены"
    );
    assert_eq!(out.wakeups, 0, "доставки не было");

    sessions.switch_model_fails.store(false, Ordering::SeqCst);
    let out2 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 1, "после восстановления доставка повторилась");
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        1,
        "ровно один промпт, без дубля"
    );
}

/// #2003: вердикт, «прочитанный» сессией автора (само-эхо сдвинуло seen
/// мимо вердикта), доезжает тестеру в re-entry промпте — держатель не
/// тратит вызовы на поиск вердикта в теле задачи.
#[tokio::test]
async fn tester_reentry_carries_verdict_after_self_echo_advanced_seen() {
    // Arrange: ревьюер опубликовал вердикт и перевёл строку в Testing; его же
    // wakeup сдвинул seen мимо вердикта — хвост пуст, маркер входа открыт
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 69, Slot::Test, "ses_tester_after_echo", "verdict-1871");
    let mut t = task(69, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_after_echo").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((69, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fake.activity_ms = Some(1000);
    let (u, _, sessions, _) = fixture_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict-1871".into(),
            created_ms: 3000,
            database_id: None,
            body: "Вердикт test-reviewer: request_changes — 1 High, 4 Common, 6 Low".into(),
        }],
        state.clone(),
        Arc::new(FixedClock),
        fake,
    );

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(out.wakeups, 1, "re-entry wake доставлен");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка за вход: {prompts:?}");
    assert!(
        prompts[0].starts_with("ses_tester_after_echo|"),
        "wake уходит в ту же сессию: {prompts:?}"
    );
    assert!(
        prompts[0].contains("Repeat testing round"),
        "дельта-промпт сохранён: {prompts:?}"
    );
    assert!(
        prompts[0].contains("1 High, 4 Common"),
        "вердикт из коммента после активности тестера едет в промпте: {prompts:?}"
    );
    assert!(
        !state.round_reentry_pending("B", 69),
        "маркер погашен доставкой"
    );
}

/// #2003 (Low-1): без пробы активности границы свежести нет — весь журнал
/// в промпт не едет; re-entry остаётся дельта-промптом, как до фикса.
#[tokio::test]
async fn tester_reentry_holds_journal_when_activity_probe_unavailable() {
    // Arrange: те же условия, что и в инциденте, но проба активности молчит
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 70, Slot::Test, "ses_tester_no_probe", "verdict-1871");
    let mut t = task(70, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_no_probe").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((70, Status::InProgress));
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fake.activity_ms = None;
    let (u, _, sessions, _) = fixture_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict-1871".into(),
            created_ms: 3000,
            database_id: None,
            body: "Вердикт: request_changes — 1 High".into(),
        }],
        state.clone(),
        Arc::new(FixedClock),
        fake,
    );

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(out.wakeups, 1, "re-entry wake доставлен");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одна доставка за вход: {prompts:?}");
    assert!(
        prompts[0].contains("Repeat testing round"),
        "дельта-промпт на месте: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("1 High"),
        "журнал без пробы активности в промпт не едет: {prompts:?}"
    );
    assert!(
        !state.round_reentry_pending("B", 70),
        "маркер погашен доставкой"
    );
}

//! Живой fail-цикл тестера и событие мягкого пинга (#2687): пины
//! доставки вердикта и текста пинга отдельным файлом
//! (канон `agents/tester.md`: новые пины — не в растущий файл сцены).

use super::*;

/// #2687 срез 3: мягкий пинг после окна называет событие, пропущенное
/// держателем, и HEAD ветки — геометрия инстанса foilcap#2583: вердикт
/// тестера создан ДО входа в статус (отчёт раньше статуса), после входа
/// комментов нет, активность дева старше вердикта. Seen стоит на вердикте
/// (wakeup-путь в этой сцене хвост уже потребил) — выборка окна идёт от
/// активности держателя. На master пинг уходит с общим lead без события.
#[tokio::test]
async fn soft_ping_names_event_and_head_when_round_opened_by_status_change() {
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            100_000_000
        }
    }
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 446, NOW - 20 * 60_000);
    state.set_last_comment_id_for("B", 446, Slot::Dev, "ses_dev_446", "tester-fail-446");
    let mut t = task(446, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_446").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: "agent".into(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::Test,
            id: "tester-fail-446".into(),
            database_id: None,
            created_ms: NOW - 22 * 60_000,
            body: "Статус: fail\nРазвёрнутый вердикт тестера".into(),
        }],
        state,
        Arc::new(BigClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, Some("deadbeefcafe1234"));

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "пинг уходит после окна ожидания");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("Статус: fail"),
        "пинг называет вердикт-событие: {sent}"
    );
    assert!(
        sent.contains("deadbeefcafe1234"),
        "пинг называет HEAD ветки: {sent}"
    );
    assert!(
        sent.contains("channel test"),
        "пинг называет канал события: {sent}"
    );
    assert!(
        !sent.contains("the status changed before this stage's first turn"),
        "отвергнутая заявкой фраза в ветке с событием не печатается: {sent}"
    );
}

/// #2687 (Low раунда 3): канальное правило выборки события — новейший
/// коммент после активности тестера несёт канал Dev (вердикт ревьюера,
/// обратное направление #2695): пинг тестера уходит с общим lead, тело
/// чужого канала не цитируется.
#[tokio::test]
async fn soft_ping_event_respects_channel_rule_for_tester_slot() {
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            100_000_000
        }
    }
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    // последний виденный статус уже Testing: повторный вход, без reentry-маркера
    state.set_last_seen_status("B", 447, Status::Testing);
    state.mark_status_entry("B", 447, NOW - 20 * 60_000);
    state.set_last_comment_id_for("B", 447, Slot::Test, "ses_tester_447", "review-verdict-447");
    let mut t = task(447, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_447").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, _) = fixture_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: "agent".into(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::Dev,
            id: "review-verdict-447".into(),
            database_id: None,
            created_ms: NOW - 22 * 60_000,
            body: "Статус: approve\nвердикт ревьюера результата".into(),
        }],
        state,
        Arc::new(BigClock),
        sessions,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "пинг уходит");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        !sent.contains("вердикт ревьюера результата") && !sent.contains("Статус: approve"),
        "чужой канал не цитируется в событие: {sent}"
    );
    assert!(
        sent.contains("read the task feed before the transition"),
        "без события остаётся общий lead: {sent}"
    );
}

/// #2687 (Low раунда 3): HEAD ветки неизвестен — событие называется, HEAD
/// честно помечен unknown; и событие без строки «Статус:» — первая строка
/// тела.
#[tokio::test]
async fn soft_ping_names_event_with_unknown_head_and_first_line_fallback() {
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            100_000_000
        }
    }
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 448, NOW - 20 * 60_000);
    state.set_last_comment_id_for("B", 448, Slot::Dev, "ses_dev_448", "evt-448");
    let mut t = task(448, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_448").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: "agent".into(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::Test,
            id: "evt-448".into(),
            database_id: None,
            created_ms: NOW - 22 * 60_000,
            body: "первая строка события\nподробности тела".into(),
        }],
        state,
        Arc::new(BigClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, None);

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "пинг уходит");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("первая строка события"),
        "fallback — первая строка тела: {sent}"
    );
    assert!(sent.contains("HEAD unknown"), "HEAD честно unknown: {sent}");
    assert!(
        !sent.contains("the status changed before this stage's first turn"),
        "фраза заявки отсутствует в ветке с событием: {sent}"
    );
}

/// #2687 (Low раунда 3): чтение комментов недоступно — выборка события
/// деградирует в прежний общий lead, пинг не блокируется. Прямой вызов
/// сталл-раунда: через run() ветка недостижима (wakeup-чтение падает
/// раньше и проход строки не доходит до сталла).
#[tokio::test]
async fn soft_ping_falls_back_to_common_lead_when_comments_read_fails() {
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    let t = dev_task(449, "ses_dev_449");
    let sessions = FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, board, sessions, _) = fixture_usecase(
        vec![t.clone()],
        vec![CommentRef {
            actor_kind: "agent".into(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::Test,
            id: "evt-449".into(),
            database_id: None,
            created_ms: NOW - 22 * 60_000,
            body: "Статус: fail".into(),
        }],
        state,
        Arc::new(FixedClock),
        sessions,
    );
    board.comments_fails.store(true, Ordering::Relaxed);
    let cup = crate::pipeline::tick::CupGate {
        policy: plan(Mode::Live, 7).policy,
        active_now: 0,
    };
    let bp = board_plan();
    let act = u
        .stall_ping_round(
            &bp,
            &t,
            Slot::Dev,
            "ses_dev_449",
            true,
            16 * 60_000,
            NOW,
            cup,
            Some(NOW - 25 * 60_000),
        )
        .await
        .unwrap();
    assert!(
        matches!(act, crate::pipeline::stall_gates::StallAct::SoftPinged),
        "пинг доставлен несмотря на отказ чтения"
    );
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead штатной ветки: {sent}"
    );
    assert!(
        !sent.contains("Статус: fail"),
        "событие без чтения не выдумывается: {sent}"
    );
}

/// #2687 (Low раунда 3): активности держателя нет — выборка события идёт
/// по хвосту после seen-курсора слота и сессии.
#[tokio::test]
async fn soft_ping_event_falls_back_to_seen_tail_without_activity() {
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 450, Slot::Dev, "ses_dev_450", "old-450");
    let t = dev_task(450, "ses_dev_450");
    let sessions = FakeSessions {
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![t.clone()],
        vec![
            CommentRef {
                actor_kind: "agent".into(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::Dev,
                id: "old-450".into(),
                database_id: None,
                created_ms: 1000,
                body: "старый отчёт".into(),
            },
            CommentRef {
                actor_kind: "agent".into(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::Test,
                id: "evt-450".into(),
                database_id: None,
                created_ms: NOW - 22 * 60_000,
                body: "Статус: fail\nвердикт после курсора".into(),
            },
        ],
        state,
        Arc::new(FixedClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, Some("cafebabe12345678"));
    let cup = crate::pipeline::tick::CupGate {
        policy: plan(Mode::Live, 7).policy,
        active_now: 0,
    };
    let bp = board_plan();
    let act = u
        .stall_ping_round(
            &bp,
            &t,
            Slot::Dev,
            "ses_dev_450",
            true,
            16 * 60_000,
            NOW,
            cup,
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        act,
        crate::pipeline::stall_gates::StallAct::SoftPinged
    ));
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("Статус: fail") && sent.contains("cafebabe12345678"),
        "событие нашлось по seen-хвосту без активности: {sent}"
    );
}

/// Прямой прогон сталл-раунда для веток выборки события: возвращает
/// доставленные промпты сессии (гейты хода — как в тестах отказа чтения).
pub(super) async fn direct_ping_prompt(
    task: Task,
    comments: Vec<CommentRef>,
    state: Arc<MemState>,
    last_activity: Option<u64>,
    head: Option<&str>,
) -> String {
    const NOW: u64 = 100_000_000;
    let slot = task.stage_slot().expect("слот стадии");
    let session = task.session_of(slot).expect("сессия слота").to_string();
    let sessions = FakeSessions {
        activity_ms: last_activity,
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![task.clone()],
        comments,
        state,
        Arc::new(FixedClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, head);
    let cup = crate::pipeline::tick::CupGate {
        policy: plan(Mode::Live, 7).policy,
        active_now: 0,
    };
    let bp = board_plan();
    let act = u
        .stall_ping_round(
            &bp,
            &task,
            slot,
            &session,
            true,
            16 * 60_000,
            NOW,
            cup,
            last_activity,
        )
        .await
        .unwrap();
    assert!(matches!(
        act,
        crate::pipeline::stall_gates::StallAct::SoftPinged
    ));
    let sent = sessions.prompts.lock().unwrap().join("\n");
    sent
}

fn cm(id: &str, channel: crate::ports::CommentChannel, created_ms: u64, body: &str) -> CommentRef {
    CommentRef {
        actor_kind: "agent".into(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms,
        body: body.into(),
    }
}

/// #2687 (ревью результата, Low): новейший коммент после активности —
/// системный пост (автопинг тика): событие не называется, уходит общий
/// lead, тело системного поста в промпт не цитируется.
#[tokio::test]
async fn soft_ping_event_skips_newest_system_post() {
    const NOW: u64 = 100_000_000;
    let sent = direct_ping_prompt(
        dev_task(461, "ses_dev_461"),
        vec![cm(
            "sys-461",
            crate::ports::CommentChannel::System,
            NOW - 22 * 60_000,
            "⏰ Stall auto-ping: the stage session has been silent",
        )],
        Arc::new(MemState(Mutex::default())),
        Some(NOW - 25 * 60_000),
        Some("head461"),
    )
    .await;
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead штатной ветки: {sent}"
    );
    assert!(
        !sent.contains("Stall auto-ping"),
        "системный пост событием не назван: {sent}"
    );
}

/// #2687 (ревью результата, Low): адресованный коммент пропускается
/// выборкой — событием становится новейший неадресованный после него.
#[tokio::test]
async fn soft_ping_event_skips_addressed_newest_comment() {
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_addressed_comment("B", 462, "addr-462");
    let sent = direct_ping_prompt(
        dev_task(462, "ses_dev_462"),
        vec![
            cm(
                "verdict-462",
                crate::ports::CommentChannel::Test,
                NOW - 23 * 60_000,
                "Статус: fail\nтело вердикта тестера",
            ),
            cm(
                "addr-462",
                crate::ports::CommentChannel::User,
                NOW - 22 * 60_000,
                "ответ адресованной роли\nадресованный текст",
            ),
        ],
        state,
        Some(NOW - 25 * 60_000),
        Some("head462"),
    )
    .await;
    assert!(
        sent.contains("Статус: fail"),
        "событие — неадресованный вердикт ниже адресованного: {sent}"
    );
    assert!(
        !sent.contains("адресованный текст"),
        "адресованный коммент в событие не попал: {sent}"
    );
}

/// #2687 (ревью результата, Low): строка «Статус:» не первой в теле —
/// заголовок события равен строке вердикта, а не первой строке.
#[tokio::test]
async fn soft_ping_headline_is_status_line_not_first_line() {
    const NOW: u64 = 100_000_000;
    let sent = direct_ping_prompt(
        dev_task(463, "ses_dev_463"),
        vec![cm(
            "evt-463",
            crate::ports::CommentChannel::Test,
            NOW - 22 * 60_000,
            "префабула отчёта\nСтатус: fail — находка тела",
        )],
        Arc::new(MemState(Mutex::default())),
        Some(NOW - 25 * 60_000),
        Some("head463"),
    )
    .await;
    assert!(
        sent.contains("Статус: fail — находка тела"),
        "заголовок — строка вердикта: {sent}"
    );
    assert!(
        !sent.contains("префабула отчёта"),
        "первая строка не цитируется: {sent}"
    );
}

/// #2687 (ревью результата, Common): срез спавна через прод-точку —
/// респавн дева на строке с fail-состоянием несёт указатель на вердикт
/// тестера в спавн-промпте.
#[tokio::test]
async fn dev_spawn_after_tester_fail_carries_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_tester_fail_state("B", 464, Some(("head464".into(), 0)));
    state.set_last_seen_status("B", 464, Status::InProgress);
    let (u, _, sessions, _) =
        usecase_with_state(vec![task(464, Status::InProgress)], PrState::Missing, state);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "дев заспавнен");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("Tester-fail cycle"),
        "указатель среза спавна в промпте респавна дева: {sent}"
    );
}

/// #2687 (ревью результата, Common): та же строка с fail-состоянием, но
/// спавн тестера — указателя нет (правило «только деву»).
#[tokio::test]
async fn tester_spawn_after_tester_fail_has_no_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_tester_fail_state("B", 465, Some(("head465".into(), 0)));
    state.set_last_seen_status("B", 465, Status::Testing);
    let (u, _, sessions, _) =
        usecase_with_state(vec![task(465, Status::Testing)], PrState::Missing, state);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "тестер заспавнен");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("stage=tester"),
        "спавн тестера состоялся: {sent}"
    );
    assert!(
        !sent.contains("Tester-fail cycle"),
        "указатель только у дева: {sent}"
    );
}
/// #2687: вердикт тестера fail (канал Test) будит dev-сессию на переходе
/// Testing → In Progress — геометрия инстанса foilcap#2583: дев idle с
/// прошлого раунда, seen стоит на старом комменте, хвост — один вердикт
/// тестера. До фикса фильтр видимых каналов срезает его, WakeAct::None.
#[tokio::test]
async fn tester_fail_comment_wakes_dev_session() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", 445, Slot::Dev, 2000);
    state.set_last_comment_id_for("B", 445, Slot::Dev, "ses_dev_445", "old-seen");
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(445, "ses_dev_445")],
        vec![
            CommentRef {
                actor_kind: "agent".into(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::Dev,
                id: "old-seen".into(),
                database_id: None,
                created_ms: 1500,
                body: "старый отчёт дева".into(),
            },
            CommentRef {
                actor_kind: "agent".into(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::Test,
                id: "tester-fail-445".into(),
                database_id: None,
                created_ms: 4000,
                body: "Статус: fail\nтело вердикта тестера".into(),
            },
        ],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.wakeups, 1,
        "вердикт тестера будит dev-сессию через границу пар (#2687 B2)"
    );
    let prompts = sessions.prompts.lock().unwrap();
    let wake = prompts
        .iter()
        .find(|p| p.contains("Wakeup"))
        .expect("wakeup-промпт доставлен");
    assert!(
        wake.contains("Статус: fail"),
        "тело вердикта в промпте: {wake}"
    );
    assert!(
        wake.contains("channel test"),
        "межпарный коммент помечен каналом: {wake}"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("tester-fail-445"),
        "seen встал на вердикт"
    );
}

/// #2687 (ревью результата, раунд 2, Low-1): стоп-правило системного поста
/// в окне с двумя комментами — новейший системный пост останавливает
/// выборку без fallback на более старый вердикт: уходит общий lead.
/// (Адресованный новейший пропускается — асимметрия зафиксирована пинами:
/// addressed отсекается фильтром до выбора, системный кандидат останавливает.)
#[tokio::test]
async fn soft_ping_event_stops_at_newest_system_post_without_fallback() {
    const NOW: u64 = 100_000_000;
    let sent = direct_ping_prompt(
        dev_task(466, "ses_dev_466"),
        vec![
            cm(
                "verdict-466",
                crate::ports::CommentChannel::Test,
                NOW - 23 * 60_000,
                "Статус: fail\nтело вердикта тестера",
            ),
            cm(
                "sys-466",
                crate::ports::CommentChannel::System,
                NOW - 22 * 60_000,
                "⚠︎ Tester gate: повторный вход в Testing на неизменном HEAD",
            ),
        ],
        Arc::new(MemState(Mutex::default())),
        Some(NOW - 25 * 60_000),
        Some("head466"),
    )
    .await;
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead без события: {sent}"
    );
    assert!(
        !sent.contains("Статус: fail"),
        "более старый вердикт под системным постом не выбирается: {sent}"
    );
}

/// #2687 (ревью результата, раунд 2, Low-2): без fail-состояния строки
/// спавн-промпт дева указателя на вердикт тестера не несёт.
#[tokio::test]
async fn dev_spawn_without_tester_fail_state_has_no_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_seen_status("B", 467, Status::InProgress);
    let (u, _, sessions, _) =
        usecase_with_state(vec![task(467, Status::InProgress)], PrState::Missing, state);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "дев заспавнен");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("stage=developer/dev"),
        "спавн дева состоялся: {sent}"
    );
    assert!(
        !sent.contains("Tester-fail cycle"),
        "без fail-состояния указателя нет: {sent}"
    );
}

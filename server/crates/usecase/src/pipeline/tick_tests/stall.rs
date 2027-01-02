//! Сцены сталл-детекта: тишина, мягкие пинги, эскалация.

use super::*;

/// Пин lifecycle-роутинга (#1248): мягкий сталл-пинг (прямой промпт) уходит
/// в гейтвей проекта; дефолтный prompt не получил.
#[tokio::test]
async fn soft_ping_prompt_routes_to_project_executor() {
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
    let mut t = task(441, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_idle").unwrap(),
    );
    t.apply_fields(f);
    let default_gw = Arc::new(FakeSessions::new());

    // молчание 16 мин, ход завершён (idle) — мягкий пинг прямым промптом
    let named_gw = Arc::new(FakeSessions {
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    });
    let u = routed_usecase(
        vec![t],
        Vec::new(),
        Arc::new(BigClock),
        default_gw.clone(),
        named_gw.clone(),
    );
    let out = u.run(&routed_plan(Mode::Live)).await.unwrap();
    assert_eq!(out.soft_pings, 1, "мягкий пинг ушёл");
    let named_prompts = named_gw.prompts.lock().unwrap();
    assert!(
        named_prompts.iter().any(|p| p.contains("Soft ping")),
        "soft-ping на гейтвее проекта: {named_prompts:?}"
    );
    assert!(
        named_prompts.iter().any(|p| p.contains("owner_answer")),
        "#1619: мягкий пинг напоминает про ответ владельца: {named_prompts:?}"
    );
    // #2788: канон релея в мягком пинге — фрагмент сервера и ветка (б).
    assert!(
        named_prompts
            .iter()
            .any(|p| p.contains("the server itself posts the reply verbatim")
                && p.contains("do not post your own copy")
                && p.contains("NOT relayed")
                && !p.contains("body/thread")),
        "#2788: мягкий пинг потерял канон релея: {named_prompts:?}"
    );
    assert!(
        named_prompts
            .iter()
            .any(|p| p.contains("implement the plan")),
        "#2271 срез E: пинг дева в In Progress называет реализацию, \
         а не только транзакционный контракт: {named_prompts:?}"
    );

    // пин агента слота и на мягком пинге (#1300)
    let switched = named_gw.switched.lock().unwrap();
    assert!(
        switched.iter().any(|s| s == "ses_dev_idle|developer"),
        "soft-ping пинит developer: {switched:?}"
    );
    assert!(
        default_gw.prompts.lock().unwrap().is_empty(),
        "дефолтный гейтвей soft-ping НЕ получил"
    );
}

/// #2016: мягкий пинг не судит ход, которого не было. Раунд открылся
/// сменой статуса ревьюером; дев-сессия молчит с прошлого раунда, ей
/// ничего не доставляли — «turn finished without transition» было бы ложью.
#[tokio::test]
async fn soft_ping_skips_round_opened_by_status_change() {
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
    let state = Arc::new(MemState(Mutex::default()));
    // пре-сию: тик зафиксирует вход в In Progress в этом раунде
    state.set_last_seen_status("B", 442, Status::ReviewResult);
    let mut t = task(442, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_new_round").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, _) =
        fixture_usecase(vec![t], Vec::new(), state, Arc::new(BigClock), sessions);

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 0, "раунд без хода держателя не пингуется");
    assert!(
        !sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("Soft ping")),
        "мягкий пинг не ушёл в сессию"
    );
}

/// #2016 (ревью Common): истинная ветка гейта — ход держателя после входа
/// в статус — обязана проходить мягкий пинг в штатном режиме.
#[tokio::test]
async fn soft_ping_fires_after_holder_turn_in_the_round() {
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
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 443, 100_000_000 - 25 * 60_000);
    let mut t = task(443, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_after_turn").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, _) =
        fixture_usecase(vec![t], Vec::new(), state, Arc::new(BigClock), sessions);

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "ход в раунде был — пинг проходит");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "обычная формулировка сохранена: {sent}"
    );
}

/// #2016 (ревью High): окно ожидания ограничено — сторож не выключается
/// бессрочно. После окна пинг уходит с честной формулировкой и запускает
/// счётчик раунда, ведущий к эскалации.
#[tokio::test]
async fn soft_ping_resumes_after_entry_window_with_honest_reason() {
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
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 444, 100_000_000 - 20 * 60_000);
    let mut t = task(444, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_no_turn_long").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(100_000_000 - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, _) = fixture_usecase(
        vec![t],
        Vec::new(),
        state.clone(),
        Arc::new(BigClock),
        sessions,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "сторож работает и без хода держателя");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("read the task feed before the transition"),
        "пинг не обвиняет держателя в отсутствовавшем ходе: {sent}"
    );
    assert!(
        !state.0.lock().unwrap().stalls.is_empty(),
        "счётчик раунда запущен — эскалация достижима"
    );
}

#[tokio::test]
async fn escalation_digest_names_last_review_session() {
    // #1311 (допокрытие тестировщика): дайджест эскалации несёт id последней
    // ревью-сессии из слота строки — владелец видит, чей раунд сорвался
    let state = Arc::new(MemState(Mutex::default()));

    // баланс 6: шесть предыдущих request_changes; прошлый тик видел ревью
    state.0.lock().unwrap().review_rounds.push((50, 6));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((50, Status::ReviewResult));

    // ревью-сессия в слоте результата — её id попадает в дайджест
    let mut t = task(50, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_live").unwrap(),
    );
    t.apply_fields(f);
    let (u, board, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    let digest = log
        .iter()
        .find(|l| l.starts_with("comment#50=⚠︎ Review-round cap"))
        .expect("дайджест эскалации");
    assert!(
        digest.contains("the last review session: ses_rev_live"),
        "id ревью-сессии в дайджесте: {digest}"
    );
    assert_eq!(state.review_rounds("B", 50), 0, "эскалация — свежий бюджет");
}

#[tokio::test]
async fn escalation_digest_without_session_is_honest_dash() {
    // пустой слот ревью (сессия не дожила до эскалации) — честное «—»,
    // не выдуманный id
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().review_rounds.push((51, 6));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((51, Status::ReviewResult));
    let (u, board, _, _) =
        usecase_with_state(vec![task(51, Status::InProgress)], PrState::Missing, state);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    let digest = log
        .iter()
        .find(|l| l.starts_with("comment#51=⚠︎ Review-round cap"))
        .expect("дайджест эскалации");
    assert!(
        digest.contains("the last review session: —"),
        "пустой слот — «—» в дайджесте: {digest}"
    );
}

#[tokio::test]
async fn escalation_set_status_failure_retries_next_transition() {
    // #1311 (ревью L2): единственная ветка деградации гварда — отказ
    // set_status на эскалации. Счётчик остаётся на капе (никаких сбросов),
    // N+1-й count-переход эскалирует снова; случайный сброс при отказе
    // потерял бы стоп-кран навсегда.
    let state = Arc::new(MemState(Mutex::default()));
    for round in 0..9u32 {
        state.0.lock().unwrap().spawn_ms.clear();
        let (u, board, _, _) = usecase_with_state(
            vec![task(47, Status::InProgress)],
            PrState::Missing,
            state.clone(),
        );
        if round == 7 {
            board.status_fails.store(true, Ordering::Relaxed);
        }
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        if round < 7 {
            assert_eq!(
                out.spawns_done, 1,
                "раунд {round}: кап не достигнут, дев работает"
            );
        } else if round == 7 {
            // кап достигнут, но set_status отказал: эскалации нет —
            // раунд 8 проходит (деградация), счётчик остаётся на капе
            let log = board.log.lock().unwrap();
            assert!(
                !log.iter()
                    .any(|l| l.starts_with("status#47=NeedsAttention")),
                "отказ set_status — статус не переведён: {log:?}"
            );
            assert!(
                !log.iter().any(|l| l.starts_with("comment#47=")),
                "дайджест при отказе set_status не уходит: {log:?}"
            );
            assert_eq!(out.spawns_done, 1, "раунд 8 проходит при деградации");
            assert_eq!(
                state.review_rounds("B", 47),
                7,
                "счётчик стоит на капе — ретрай на следующем переходе"
            );
            board.status_fails.store(false, Ordering::Relaxed);
        } else {
            // N+1-й count-переход: эскалация повторяется успешно
            let log = board.log.lock().unwrap();
            assert!(
                log.iter()
                    .any(|l| l.starts_with("status#47=NeedsAttention")),
                "ретрай эскалации — строка в Needs attention: {log:?}"
            );
            assert!(
                log.iter()
                    .any(|l| l.starts_with("comment#47=⚠︎ Review-round cap")),
                "дайджест уходит при успешном ретрае: {log:?}"
            );
            assert_eq!(out.spawns_done, 0, "9-й раунд не назначается");
            assert_eq!(
                state.review_rounds("B", 47),
                0,
                "после успешной эскалации — свежий бюджет"
            );
            break;
        }

        // строка уезжает на ревью и возвращается: очередной request_changes
        let mut t = task(47, Status::ReviewResult);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse(&format!("ses_fix{round}")).unwrap(),
        );
        t.apply_fields(f);
        let (u2, _, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
        let _ = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    }
}

#[tokio::test]
async fn soft_ping_wakes_idle_session_without_transaction() {
    // Санкция владельца 16.11: сессия завершила активность, статус не
    // переведён → мягкий пинг ПРЯМЫМ промптом в сессию через 15 мин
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
    let mut t = task(64, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_64").unwrap(),
    );
    t.apply_fields(f);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        // молчание 16 мин, ход завершён (idle)
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        ..Default::default()
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 1, "мягкий пинг ушёл в сессию");
    assert!(sess
        .prompts
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.contains("Soft ping")));

    // #1923 (ревью Common-2): мягкий пинг — тоже промпт в живую сессию
    // стадии; модель приводится к карте до хода, как на wakeup.
    let events = sess.wake_events.lock().unwrap();
    let switch_at = events
        .iter()
        .position(|e| e.starts_with("switch-model|ses_dev_64"))
        .expect("мягкий пинг актуализирует модель живой сессии");
    let prompt_at = events
        .iter()
        .position(|e| e.starts_with("prompt|ses_dev_64"))
        .expect("мягкий пинг доставлен");
    assert!(
        switch_at < prompt_at,
        "сначала switch-model, потом ping: {events:?}"
    );
}

#[tokio::test]
async fn soft_ping_held_when_cup_full_then_delivered_on_free_slot() {
    // #1313: мягкий пинг — запуск хода, тот же LLM-слот, что будильник и
    // спавн (UC-05 «все новые запуски ходов откладываются»). Кап полон —
    // доставка держится без mark_stall_ping (ретрай следующим тиком),
    // на освободившемся слоте уходит.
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
    let mut t = task(64, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_64").unwrap(),
    );
    t.apply_fields(f);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        // молчание 16 мин, ход завершён (idle)
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    });

    // кап полон: чужая busy-сессия занимает единственный слот
    sess.extra.lock().unwrap().push(crate::ports::SessionInfo {
        id: "ses_cap_filler".into(),
        parent_id: None,
        title: String::new(),
        agent: String::new(),
        directory: String::new(),
        updated_ms: 0,
        outcome: String::new(),
        total_tokens: 100,
        busy: true,
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: state.clone(),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.soft_pings, 0, "кап полон — мягкий пинг не доставляется");
    assert_eq!(out.soft_pings_deferred, 1, "холд пинга наблюдаем");
    assert!(
        !sess
            .prompts
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("Мягкий пинг")),
        "промпта нет"
    );
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "mark_stall_ping при холде не пишется — доставка ретраится"
    );

    // слот освободился — пинг уходит следующим тиком
    sess.extra.lock().unwrap().clear();
    let out2 = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out2.soft_pings, 1, "свободный слот — пинг доставлен");
    assert_eq!(out2.soft_pings_deferred, 0);
}

/// #1313 (ревью High): доставленный пинг занимает слот в счётчике тика —
/// две idle-строки со ставшими ходами при капе 1 получают РОВНО ОДИН пинг
/// за тик (вторая видит инкремент и держится); без инкремента масс-сталл
/// оверселлит кап (класс общего счётчика #1200/#1244).
#[tokio::test]
async fn soft_ping_mass_stall_oversell_is_capped() {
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
    let rows: Vec<Task> = [71, 72]
        .iter()
        .map(|n| {
            let mut t = task(*n, Status::InProgress);
            let mut f = TaskFields::default();
            f.set_session(
                Slot::Dev,
                uwuwu_domain::SessionRef::parse(&format!("ses_dev_{n}")).unwrap(),
            );
            t.apply_fields(f);
            t
        })
        .collect();
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(rows),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    });
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out.soft_pings, 1,
        "масс-сталл при капе 1: ровно один пинг за тик — инкремент слота виден второй строке"
    );
    assert_eq!(
        out.soft_pings_deferred, 1,
        "вторая строка держится уже обновлённым счётчиком"
    );
    assert_eq!(
        sess.prompts.lock().unwrap().len(),
        1,
        "промпт один — оверселла нет"
    );
}

/// Инцидент 18.11 (#1281): рестарт uwuwu-server не должен парковать живые
/// stage-сессии сталл-детектом. Геометрия прод: persisted count=2 (два
/// автопинга ДО рестарта, volume /data переживает пересоздание контейнера),
/// первый тик нового процесса — эскалация по чужому раунду пингов без
/// единого доставленного в этом процессе пинга. Эскалация требует пингов,
/// доставленных в текущем процессе: раунд из-под рестарта недействителен,
/// строка получает свежий раунд (пинг), не парковку.
#[tokio::test]
async fn restored_counters_from_previous_process_do_not_escalate_on_first_tick() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        // silence 25 мин (≥ soft gate 15), ход завершён (idle)
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..Default::default()
    });

    // persisted стейт из-под рестарта: два пинга раунда, последний 35 мин
    // назад — ДО старта текущего процесса (boot_ms = NOW)
    let seeded = MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    }));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: Arc::new(seeded),
        boot_ms: NOW,
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_flagged, 0,
        "первый тик после рестарта не эскалирует по до-рестартным каунтерам"
    );
    assert_eq!(
        out.soft_pings, 1,
        "строка получила свежий раунд: живой пинг"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется без доставленных в процессе пингов"
    );
}

/// Контр-тест той же механики: пинги раунда, доставленные В текущем
/// процессе (после boot), эскалируют по обычной семантике — сброс
/// раунда не отменяет сталл-детект как класс.
#[tokio::test]
async fn counters_earned_by_current_process_still_escalate() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..Default::default()
    });

    // процесс стартовал 50 мин назад; оба пинга раунда — после старта
    let seeded = MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    }));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: Arc::new(seeded),
        boot_ms: NOW - 50 * 60_000,
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_flagged, 1,
        "раунд, заработанный текущим процессом, эскалирует как раньше"
    );

    // Различение причин (#1281): подпись эскалации — действенный
    // diagnose-сигнал, а не «после двух автопингов» без вердикта пробы
    let log = board.log.lock().unwrap();
    let comment = log
        .iter()
        .find(|l| l.starts_with("comment#64="))
        .expect("эскалация постит коммент");
    assert!(
        comment.contains("with the session alive"),
        "подпись различает причину: агент молчит при живой сессии"
    );
    assert!(
        comment.contains("executor probe: alive"),
        "вердикт пробы в подписи"
    );
    assert!(
        comment.contains("auto-pings in the round: 2"),
        "счётчик доставленных пингов раунда в подписи"
    );
}

/// Пин ADR-101 (#1313): Design-фантом (ход умер, запись сессии жива,
/// тишина) проходит сталл-детект наравне с In Progress — эскалация
/// уводит статус из LLM-активных, слот CUP освобождается.
#[tokio::test]
async fn design_phantom_stall_escalates_and_frees_cup_slot() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let mut design = task(45, Status::Design);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Design,
        uwuwu_domain::SessionRef::parse("ses_design_45").unwrap(),
    );
    design.apply_fields(f);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![design]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..Default::default()
    });

    // раунд пингов Design-статуса, заработанный текущим процессом
    let seeded = MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (45, Status::Design, NOW - 40 * 60_000),
            (45, Status::Design, NOW - 35 * 60_000),
        ],
        ..Default::default()
    }));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: Arc::new(seeded),
        boot_ms: NOW - 50 * 60_000,
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_flagged, 1,
        "Design-фантом эскалирует — сталл-детект слот-генеричен"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#45=NeedsAttention")),
        "статус ушёл из LLM-активных — слот капа свободен"
    );
}

/// Срез честности пробы (#1281): недостоверная проба активности (Err) —
/// отказ сталл-прохода строки фиксируется в outcome как probe_failed,
/// без эскалации и без записи каунтеров пингов.
#[tokio::test]
async fn probe_failure_records_outcome_without_escalation_or_counters() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        activity_fails_sessions: Mutex::new(vec!["ses_dev_64".into()]),
        ..Default::default()
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: state.clone(),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.probe_failed, 1, "недостоверная проба видна в outcome");
    assert_eq!(out.stall_flagged, 0, "эскалации по недостоверной пробе нет");
    assert_eq!(
        out.soft_pings, 0,
        "пинг по ненадёжному вердикту не отправляется"
    );
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "каунтеры пингов не пишутся при недостоверной пробе"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется по недостоверной пробе"
    );
}

/// Изоляция построчная (#1281): массовый отказ пробы не глушит обработку
/// остальных строк — четыре строки слепы, пятая с достоверной пробой
/// получает свой сталл-вердикт; отказные считаются в outcome.
#[tokio::test]
async fn probe_failure_isolated_per_row_other_rows_processed() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let mut rows = Vec::new();
    for n in 61..66u64 {
        rows.push(dev_task(n, &format!("ses_dev_{n}")));
    }
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(NOW - 16 * 60_000),
        idle_reply: true,

        // четыре строки слепы — ниже порога деградации (5), изоляция чистая
        activity_fails_sessions: Mutex::new(vec![
            "ses_dev_61".into(),
            "ses_dev_62".into(),
            "ses_dev_63".into(),
            "ses_dev_64".into(),
        ]),
        ..Default::default()
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.probe_failed, 4,
        "полоса отказов считается построчно — ниже порога деградации, изоляция чистая"
    );
    assert_eq!(
        out.soft_pings, 1,
        "строка с достоверной пробой обработана: живой пинг ушёл"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "массовый отказ пробы не паркует строки"
    );
}

/// Регресс-пин #1281 (тестировщик): сброс раунда из-под рестарта должен
/// давать НАСТОЯЩИЙ свежий раунд — до двух пингов текущего процесса до
/// любой эскалации, и подпись эскалации считает доставленные пинги
/// текущего процесса. Сценарий: persisted count=2 (до рестарта) → тик 1:
/// round_stale + пинг; +30 мин тик 2: второй пинг (не эскалация);
/// +30 мин тик 3: эскалация с «автопингов в раунде: 2».
#[tokio::test]
async fn stale_round_survives_restart_bootstrap_ping_then_escalation() {
    // #1585 (ветка А — санкция владельца 24.11: «Рестарт не должен
    // приводить к потерям») на инварианте #1281: сталый раунд НЕ сбрасывается
    // (никаких round_stale-сбросов), но эскалация требует пинга, доставленного
    // текущим процессом: тик 1 — бутстрап-пинг поверх сталого счётчика,
    // тик 2 — эскалация с честным счётчиком раунда (2 до рестарта + 1)
    const BOOT: u64 = 100_000_000;
    struct SettableClock(Arc<Mutex<u64>>);
    impl Clock for SettableClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            *self.0.lock().unwrap()
        }
    }
    let now = Arc::new(Mutex::new(BOOT));
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        // сессия молчит весь сценарий (25 мин до первого тика, дальше — тишина)
        activity_ms: Some(BOOT - 25 * 60_000),
        idle_reply: true,
        ..Default::default()
    });

    // persisted стейт из-под рестарта: два пинга ДО старта процесса
    let seeded = MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, BOOT - 40 * 60_000),
            (64, Status::InProgress, BOOT - 35 * 60_000),
        ],
        ..Default::default()
    }));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(SettableClock(now.clone())),
        state: Arc::new(seeded),
        boot_ms: BOOT,
        ..base_usecase()
    };

    // тик 1 (сразу после рестарта): раунд переживает рестарт без сброса —
    // бутстрап-пинг доказывает доставку в этом процессе
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 0, "тик 1 не эскалирует");
    assert_eq!(out.soft_pings, 1, "тик 1: бутстрап-пинг сталого раунда");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.contains("round_stale")),
            "сброс сталого раунда снесён (#1585): {log:?}"
        );
    }

    // счётчик раунда персистится без сброса: 2 до рестарта + 1 бутстрап
    let (_, _, count) = u.state.stall_ping("B", 64).expect("раунд жив");
    assert_eq!(
        count, 3,
        "раунд продолжен из state: сталые пинги не вычеркнуты"
    );

    // тик 2 (+30 мин): доставка доказана (бутстрап в этом процессе) —
    // эскалация с честным счётчиком
    *now.lock().unwrap() = BOOT + 30 * 60_000;
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_flagged, 1,
        "тик 2: бутстрап-пинг доставлен, тишина продолжается — эскалация"
    );
    let log = board.log.lock().unwrap();
    let comment = log
        .iter()
        .find(|l| l.starts_with("comment#64="))
        .expect("эскалация постит коммент");
    assert!(
        comment.contains("auto-pings in the round: 3"),
        "подпись несёт полный счётчик раунда (2 до рестарта + бутстрап): {comment}",
    );
}

/// Срез 4 (#1281): недостоверная проба живости в момент эскалации —
/// эскалация не выполняется, отказ фиксируется как probe_failed
/// (повтор на следующем тике, когда проба вернётся к правде).
#[tokio::test]
async fn escalation_deferred_when_liveness_probe_unreliable() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        liveness_unknown: true,
        ..Default::default()
    });

    // раунд, заработанный текущим процессом (boot давно): обычная
    // эскалация заблокирована только недостоверной пробой
    let seeded = MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    }));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: Arc::new(seeded),
        boot_ms: NOW - 50 * 60_000,
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_flagged, 0,
        "эскалация не выполняется по недостоверной пробе"
    );
    assert_eq!(out.probe_failed, 1, "отказ пробы виден в outcome");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "строка не паркуется, пока проба недостоверна"
    );
}

#[tokio::test]
async fn busy_session_not_pinged_early() {
    // ход идёт (последнее сообщение — не ответ агента): мягкий порог не
    // срабатывает, классический сталл ждёт свой час (#161 — длинные
    // операции не пингуем)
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
    let mut t = task(63, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_63").unwrap(),
    );
    t.apply_fields(f);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        // молчание ~30 мин (tool-call висит), idle_reply = false
        activity_ms: Some(100_000_000 - 30 * 60_000),
        idle_reply: false,
        specs: Mutex::default(),
        live: Mutex::default(),
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        ..Default::default()
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_pings + out.soft_pings,
        0,
        "busy-сессия не пингуется (ход идёт)"
    );
    assert!(sess.prompts.lock().unwrap().is_empty());
}

// --- Мёртвый/транзиентно отказавший ход: возврат вместо парковки (#2793) ---

const DEAD_TURN_NOW: u64 = 100_000_000;

pub(super) fn dead_probe(death: u64) -> crate::ports::TurnProbe {
    crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: "aborted".into(),
            status: None,
            message: "Execution was interrupted repeatedly".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(death),
    }
}

/// Риг эскалации сталла (#2793): дев-строка молчит 25 мин (ход
/// завершён), раунд из двух пингов заработан текущим процессом —
/// тик сразу эскалирует. `seeded=false` — свежий раунд (пинг, не
/// эскалация).
pub(super) fn dead_turn_rig(
    number: u64,
    seeded: bool,
    probe: Option<crate::ports::TurnProbe>,
) -> (
    TickUseCase,
    Arc<FakeBoard>,
    Arc<FakeSessions>,
    Arc<MemState>,
) {
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            DEAD_TURN_NOW
        }
    }
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(number, &format!("ses_dev_{number}"))]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(DEAD_TURN_NOW - 25 * 60_000),
        idle_reply: true,
        turn_probe: Mutex::new(probe),
        ..Default::default()
    });
    let mut inner = MemStateInner::default();
    if seeded {
        inner.stalls = vec![
            (number, Status::InProgress, DEAD_TURN_NOW - 40 * 60_000),
            (number, Status::InProgress, DEAD_TURN_NOW - 35 * 60_000),
        ];
    }
    let state = Arc::new(MemState(Mutex::new(inner)));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        clock: Arc::new(BigClock),
        state: state.clone(),
        boot_ms: DEAD_TURN_NOW - 50 * 60_000,
        ..base_usecase()
    };
    (u, board, sess, state)
}

/// Перезасев раунда сталла после возврата (тик между эпизодами не
/// двигает часы): два пинга, последний — за пределами интервала.
fn reseed_round(state: &MemState, number: u64, status: Status) {
    state.0.lock().unwrap().stalls.extend([
        (number, status, DEAD_TURN_NOW - 40 * 60_000),
        (number, status, DEAD_TURN_NOW - 35 * 60_000),
    ]);
}

pub(super) fn board_comment(board: &FakeBoard, number: u64) -> String {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|l| l.starts_with(&format!("comment#{number}=")))
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn dead_turn_returns_instead_of_parking() {
    // #2793: aborted-ход при живой сессии — возврат в стадию комментом,
    // без Needs attention; раунд сталла сброшен, счётчик тика растёт.
    let (u, board, _sess, state) = dead_turn_rig(64, true, Some(dead_probe(777)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "ход возвращён в стадию");
    assert_eq!(out.stall_flagged, 0, "парковки нет");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "статус не тронут"
    );
    let comment = board_comment(&board, 64);
    assert!(
        comment.contains("Continue the task from where you stopped"),
        "инструкция продолжения в комменте-причине: {comment}"
    );
    assert!(
        comment.contains("check the result of your last completed action"),
        "проверка последнего действия перед повтором: {comment}"
    );
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "раунд сталла сброшен clear_stall"
    );
}

#[tokio::test]
async fn turn_probe_err_defers_escalation() {
    // #2793: проба хода недостоверна (Err) → ProbeFailed, ни парковки,
    // ни возврата — эскалация отложена на следующий тик.
    let (u, board, sess, _state) = dead_turn_rig(64, true, Some(dead_probe(777)));
    sess.turn_probe_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.probe_failed, 1, "ProbeFailed учтён");
    assert_eq!(out.stall_flagged, 0);
    assert_eq!(out.turn_returned, 0);
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "ни парковки, ни статуса"
    );
}

#[tokio::test]
async fn auth_turn_error_parks_with_kind_suffix() {
    // #2793: auth-ошибка хода (вариант B — владельцу) → парковка как
    // прежде, подпись называет класс ошибки.
    let probe = crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: "provider.auth".into(),
            status: Some(401),
            message: "Unauthorized".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(777),
    };
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(probe));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 1, "auth паркуется владельцу");
    assert_eq!(out.turn_returned, 0);
    assert!(
        board_comment(&board, 64).contains("Last turn error: provider.auth"),
        "суффикс класса ошибки в подписи парковки"
    );
}

#[tokio::test]
async fn transient_503_turn_returns_like_aborted() {
    // #2793 вариант B: 503/transport — та же ветка возврата, что aborted.
    let probe = crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: "provider.transport".into(),
            status: Some(503),
            message: "Timed out waiting for response headers".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(777),
    };
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(probe));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "транзиентный ход возвращён");
    assert_eq!(out.stall_flagged, 0);
    assert!(
        board_comment(&board, 64).contains("transient provider failure"),
        "причина в комменте называет класс: {}",
        board_comment(&board, 64)
    );
}

#[tokio::test]
async fn superseded_error_parks_with_kind_suffix() {
    // #2793: старая aborted-ошибка + ход продолжился (superseded) →
    // парковка с суффиксом, возврата нет.
    let mut probe = dead_probe(777);
    probe.superseded = true;
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(probe));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 1);
    assert_eq!(out.turn_returned, 0);
    assert!(
        board_comment(&board, 64).contains("Last turn error: aborted"),
        "superseded-ошибка всё равно в подписи"
    );
}

#[tokio::test]
async fn two_dead_turns_return_third_parks_at_bound() {
    // #2793: граница эпизода — два возврата (разные смерти), третья → парковка.
    let (u, board, sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "первая смерть возвращена");
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(2000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "вторая смерть возвращена");
    assert_eq!(out.stall_flagged, 0);
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(3000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 0, "граница исчерпана — возврата нет");
    assert_eq!(out.stall_flagged, 1, "третья смерть паркует");
    assert!(
        board_comment(&board, 64).contains("Automatic turn returns delivered in this episode: 2"),
        "парковка с числом доставок: {}",
        board_comment(&board, 64)
    );
}

#[tokio::test]
async fn same_dead_turn_twice_parks() {
    // #2793: та же смерть (death_created_ms повторно) — возврат уже
    // был, повторно не будим: парковка с числом доставок 1.
    let (u, board, _sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1);
    reseed_round(&state, 64, Status::InProgress);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 0, "та же смерть не возвращается дважды");
    assert_eq!(out.stall_flagged, 1);
    assert!(
        board_comment(&board, 64).contains("Automatic turn returns delivered in this episode: 1"),
        "парковка с числом доставок: {}",
        board_comment(&board, 64)
    );
}

#[tokio::test]
async fn status_change_resets_turn_return_bound() {
    // #2793: граница по ключу (доска, номер, слот, статус): граница
    // In Progress исчерпана, смена статуса (Design) — новый эпизод,
    // третья смерть возвращается, а не паркует.
    let (u, board, sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1);
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(2000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "граница In Progress: два возврата");

    let mut design = task(64, Status::Design);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Design,
        uwuwu_domain::SessionRef::parse("ses_design_64").unwrap(),
    );
    design.apply_fields(f);
    *board.rows.lock().unwrap() = vec![design];
    // uwuwu#3009 срез 2: раунд Design заработан после входа в Design
    // (45 мин назад); пинги -40/-35 моложе входа — счётчик не сбрасывается.
    state.set_last_seen_status("B", 64, Status::Design);
    state.mark_status_entry("B", 64, DEAD_TURN_NOW - 45 * 60_000);
    reseed_round(&state, 64, Status::Design);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(3000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.turn_returned, 1,
        "новый статус — граница с нуля, возврат снова работает"
    );
    assert_eq!(out.stall_flagged, 0, "парковки по чужой границе нет");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "строка не парковалась ни разу"
    );
}

#[tokio::test]
async fn turn_probe_not_called_before_escalation() {
    // #2793: проба хода живёт только на эскалации — свежий раунд
    // (мягкий пинг) пробу не вызывает.
    let (u, _board, sess, _state) = dead_turn_rig(64, false, Some(dead_probe(777)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 1, "обычный раунд пинга");
    assert_eq!(
        sess.turn_probe_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "проба хода до эскалации не ходит"
    );
}

/// Ключ границы рига (#2793): доска «B» фикстуры, дев-слот, In Progress.
fn dead_turn_key(number: u64) -> (String, u64, String, String) {
    (
        "B".to_string(),
        number,
        crate::naming::slot_key(Slot::Dev).to_string(),
        crate::naming::status_name(Status::InProgress).to_string(),
    )
}

#[tokio::test]
async fn bound_record_survives_failed_park() {
    // #2793 ревью Common-1: запись границы снимается ТОЛЬКО после
    // успешной парковки. Отказ set_status на третьей смерти не теряет
    // границу: следующий тик паркует повторно с прежним счётом доставок,
    // а не раздаёт возвраты с нуля.
    let (u, board, sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1);
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(2000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "граница: два возврата в эпизоде");

    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(3000));
    board
        .status_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "парковка не состоялась (set_status отказал)"
    );
    let rec = u
        .turn_returns
        .lock()
        .unwrap()
        .get(&dead_turn_key(64))
        .copied();
    assert_eq!(
        rec.map(|r| r.count),
        Some(2),
        "запись границы пережила отказ парковки с прежним счётом"
    );

    board
        .status_fails
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 1, "повторная попытка паркует");
    assert_eq!(out.turn_returned, 0, "возвратов с нуля не раздано");
    assert!(
        board_comment(&board, 64).contains("Automatic turn returns delivered in this episode: 2"),
        "парковка с прежним числом доставок: {}",
        board_comment(&board, 64)
    );
    assert!(
        u.turn_returns
            .lock()
            .unwrap()
            .get(&dead_turn_key(64))
            .is_none(),
        "успешная парковка снимает запись"
    );
}

#[tokio::test]
async fn status_reentry_resets_turn_return_bound() {
    // #2793 ревью Low-1: цикл статусов через тот же статус (In Progress →
    // Result review → In Progress) даёт тот же ключ границы; новый вход
    // в статус (status_entry_ms) обнуляет эпизод — первая смерть нового
    // раунда возвращается, а не паркует с прежним счётом.
    let (u, board, sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1);
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(2000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "граница исчерпана в первом эпизоде");

    // uwuwu#3009 срез 2: вход в статус раньше пересеянных пингов (-40/-35) —
    // раунд заработан в новом эпизоде, сброс идёт по границе, не по счётчику.
    state.mark_status_entry("B", 64, DEAD_TURN_NOW - 45 * 60_000);
    reseed_round(&state, 64, Status::InProgress);
    *sess.turn_probe.lock().unwrap() = Some(dead_probe(3000));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.turn_returned, 1,
        "новый вход в статус — граница с нуля, возврат снова работает"
    );
    assert_eq!(
        out.stall_flagged, 0,
        "парковки по счёту прошлого эпизода нет"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "строка не парковалась"
    );
}

#[tokio::test]
async fn empty_kind_transient_returns_with_unknown_label() {
    // #2793 ревью Low-3: транзиент по статусу 503 при пустом kind —
    // коммент возврата называет класс «unknown», а не пустую строку.
    let probe = crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: String::new(),
            status: Some(503),
            message: "upstream down".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(777),
    };
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(probe));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "503 без kind — транзиент, возврат");
    let comment = board_comment(&board, 64);
    assert!(
        comment.contains("error kind: unknown"),
        "пустой kind нормализован в unknown: {comment}"
    );
    assert!(
        !comment.contains("error kind: )"),
        "пустого kind в комменте нет: {comment}"
    );
}

#[tokio::test]
async fn turn_return_bound_pruned_for_left_rows() {
    // #2793 ревью Low-1: записи строк, ушедших из контура, чистятся на
    // полном зрении досок — карта процесса не растёт безгранично.
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1);
    assert_eq!(
        u.turn_returns.lock().unwrap().len(),
        1,
        "запись эпизода есть"
    );
    *board.rows.lock().unwrap() = Vec::new();
    let _out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        u.turn_returns.lock().unwrap().is_empty(),
        "ушедшая строка вычищена из карты границы"
    );
}

#[test]
fn turn_return_prune_uses_board_snapshot_and_full_sight_guard() {
    // #2793 ревью Low-1 раунда 2: прунинг строится по снапшоту досок до
    // дебаг-фильтра кандидатов (прецедент question_live_rows) и не ходит
    // при неполном зрении.
    use crate::pipeline::stall_gates::{TurnBoundKey, TurnReturnRecord};
    use crate::pipeline::tick::prune_turn_returns;
    use std::collections::HashMap;
    let plan = board_plan();
    let rec = TurnReturnRecord {
        handled_death_created_ms: Some(1),
        count: 1,
        episode_entry_ms: 0,
    };
    let boards = vec![(&plan, vec![dev_task(64, "ses_dev_64")])];

    let mut map: HashMap<TurnBoundKey, TurnReturnRecord> =
        [(dead_turn_key(64), rec), (dead_turn_key(65), rec)]
            .into_iter()
            .collect();
    prune_turn_returns(&mut map, &boards, &[]);
    assert!(
        map.contains_key(&dead_turn_key(64)),
        "строка снапшота остаётся"
    );
    assert!(
        !map.contains_key(&dead_turn_key(65)),
        "отсутствующая в снапшоте снята"
    );

    let mut guarded: HashMap<TurnBoundKey, TurnReturnRecord> =
        [(dead_turn_key(64), rec), (dead_turn_key(65), rec)]
            .into_iter()
            .collect();
    prune_turn_returns(&mut guarded, &boards, &["B".to_string()]);
    assert_eq!(guarded.len(), 2, "неполное зрение — пруна нет");
}

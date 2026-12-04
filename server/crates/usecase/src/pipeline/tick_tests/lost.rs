//! Потерянные сессии: dead-детект, воскрешение, респавны.
//!
//! Сцены перенесены из tick_tests.rs без правок (#1864).

use super::*;

#[tokio::test]
async fn kick_unfreezes_dead_dev_session() {
    // #397: кик владельца в стадию с мёртвой дев-ячейкой обязан
    // разворачиваться: мёртвая сессия снимается, свежий исполнитель
    // спавнится (через гейт — не-high в пике останется замороженным)
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(33, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_dev").unwrap(),
    );
    t.apply_fields(f);
    state.0.lock().unwrap().statuses.push((33, Status::Testing));
    let (u, board, sessions, _) = usecase_with_state(vec![t], PrState::Missing, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_dev".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("clear#33=")),
        "мёртвая дев-сессия снята при кике: {log:?}"
    );
    assert_eq!(out.spawns_done, 1, "свежий исполнитель заспавнен");
}

#[tokio::test]
async fn direct_row_with_dead_session_is_never_respawned() {
    // #1616 (срез 4): контракт #1357 безусловен — direct-строке фабрика
    // никого не спавнит, включая респавн по мёртвой сессии; строка тихо
    // ждёт владельца: ячейка не чистится, эскалаций нет
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(50, Status::InProgress);
    // флаг едет в полях носителя (#1616): apply_fields перезаписывает
    // direct безусловно — set_direct до enrichment затёрся бы
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_direct_dead").unwrap(),
    );
    f.set_direct(true);
    t.apply_fields(f);
    // тот же раунд (prev=In Progress) — респавн-путь, не кик-разморозка
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((50, Status::InProgress));
    let (u, board, sessions, _) = usecase_with_state(vec![t], PrState::Missing, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_direct_dead".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "direct-строка не респавнится");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#50=")),
        "ячейку direct-строки конвейер не чистит: {log:?}"
    );
}

#[tokio::test]
async fn direct_row_with_lost_session_is_never_resurrected() {
    // #1616 (срез 4, тестировщик): lost-resurrection-рука — тоже спавн;
    // direct-строке запрещён контрактом #1357 безусловно. Гард стоит до
    // hold/policy/resurrection: исход LostAct::Counted — тихий no-op,
    // строка ждёт владельца (ни create, ни эскалации, ни чистки ячейки).
    // Дифференциал от T2 (#1288): без гарда resurrection предпринимается
    // на первом тике (create проходит) — тест падает.
    let mut t = task(51, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_direct_lost").unwrap(),
    );
    f.set_direct(true);
    t.apply_fields(f);
    let mut sessions = FakeSessions::new();
    // исполнитель подтвердил потерю: доставка 404 при пустом списке —
    // маршрутизация уходит в lost-руку (не десинк, не blind)
    sessions.prompt_lost_all = true;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        comments: foreign_comment(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
    });
    let sessions = Arc::new(sessions);
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs,
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.spawns_done, 0,
        "resurrection direct-строки не предпринята"
    );
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "гард lost-руки: create не вызывался (LostAct::Counted до resurrection)"
    );
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "сирота-зачистки нет: спавн не начинался"
    );
    assert_eq!(
        out.session_lost_flagged, 0,
        "эскалаций нет — строка тихо ждёт владельца"
    );
    assert_eq!(
        out.lost_deferred, 0,
        "исход Counted, не Deferred — гард раньше policy-гейта"
    );
    assert_eq!(out.held_live, 0, "гард раньше hold по живой сестре");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#51=")),
        "ячейку direct-строки конвейер не чистит: {log:?}"
    );
}

#[tokio::test]
async fn respawn_held_under_cup() {
    // респавн = фактический спавн: CUP-кап держит его как прямой спавн
    let mut t = task(37, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::High);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_37").unwrap(),
    );
    t.apply_fields(f);
    // тот же раунд — путь чистого respawn
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((37, Status::InProgress));
    let (u, _, sessions, _) = peak_usecase(vec![t], Vec::new(), state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_37".into());
    // cup=0: даже одна кандидату-строка не влезает (active 0 >= 0)
    let out = u.run(&peak_plan(Mode::Live, 0)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "респавн держится CUP-капом"
    );
    assert_eq!(out.wakeups_deferred, 1);
}

#[tokio::test]
async fn respawn_escalation_does_not_count_wakeups() {
    // Low-находка ревью: луп-гвард Escalate (без спавна) не накручивает
    // счётчики запусков — строка уходит в Needs attention
    let mut t = task(38, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::High);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_38").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((38, Status::InProgress));
    // луп-гвард на эскалации: 5 повторов без прогресса статуса
    state
        .0
        .lock()
        .unwrap()
        .loops
        .push((38, Slot::Dev, Status::InProgress, 5));
    let (u, board, sessions, _) = peak_usecase(vec![t], Vec::new(), state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_38".into());
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "эскалация — не будильник");
    assert_eq!(out.spawns_done, 0, "эскалация — не спавн");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.starts_with("status#38=NeedsAttention")),
        "строка ушла в Needs attention: {log:?}"
    );
}

#[tokio::test]
async fn respawns_within_tick_do_not_oversell_cup() {
    // Low-находка ревью: global_active — снапшот обхода; несколько мёртвых
    // stage-строк в одном тике не оверселяют кап — счётчик инкрементится
    // по факту спавна
    let mut rows = Vec::new();
    for n in [50u64, 51] {
        let mut t = task(n, Status::InProgress);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse(&format!("ses_dead_{n}")).unwrap(),
        );
        t.apply_fields(f);
        rows.push(t);
    }
    rows.push(task(52, Status::InProgress));
    // тот же раунд (prev=In Progress) — дед-строки идут респавн-путём,
    // не кик-разморозкой
    let state = Arc::new(MemState(Mutex::default()));
    {
        let mut g = state.0.lock().unwrap();
        g.statuses.push((50, Status::InProgress));
        g.statuses.push((51, Status::InProgress));
    }
    let (u, _, sessions, _) = usecase_with_state(rows, PrState::Missing, state);
    {
        let mut dead = sessions.dead_sessions.lock().unwrap();
        dead.push("ses_dead_50".into());
        dead.push("ses_dead_51".into());
    }
    // cup=2, busy=0: оба респавна проходят (active_now 0→2), кандидат
    // упирается в наполненный кап — оверселла нет
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.spawns_done, 2, "два респавна заполняют кап");
    assert_eq!(out.held_cup, 1, "кандидат удержан наполненным капом");
    assert_eq!(out.wakeups_deferred, 0, "респавны не отложены — busy=0");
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
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        // молчание ~30 мин (tool-call висит), idle_reply = false
        activity_ms: Some(100_000_000 - 30 * 60_000),
        idle_reply: false,
        specs: Mutex::default(),
        live: Mutex::default(),
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        prompt_fails: false,
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        ..Default::default()
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(BigClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.stall_pings + out.soft_pings,
        0,
        "busy-сессия не пингуется (ход идёт)"
    );
    assert!(sess.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dev_session_survives_all_transitions() {
    // Канон сессий: дев-сессия едина между этапами и откатами —
    // переходы стадий её никогда не снимают
    let state = Arc::new(MemState(Mutex::default()));
    for status in [
        Status::Design,
        Status::ReviewPlan,
        Status::InProgress,
        Status::ReviewResult,
    ] {
        let mut t = task(32, status);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse("ses_dev_forever").unwrap(),
        );
        t.apply_fields(f);
        let (u, board, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
        u.run(&plan(Mode::Live, 7)).await.unwrap();
        let mut log = board.log.lock().unwrap();
        assert!(
            !log.iter()
                .any(|l| l.starts_with("clear#32=") && l.contains("Dev")),
            "dev-ячейка неприкосновенна ({status:?}): {log:?}"
        );
        log.clear();
    }
}

#[tokio::test]
async fn dreamer_respawns_when_linked_dreamer_session_dead() {
    // Линк на умерший носитель: спавн нового + релинк + повторный прогон.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_gone");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "мёртвый носитель — респавн");
    let created = sessions.spawned.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert_eq!(
        state.dreamer_session("ses_target"),
        Some(created[0].clone()),
        "линк перезаписан на новый носитель"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].starts_with(&format!("{}|", created[0])),
        "прогон — в новый носитель"
    );
    assert!(
        prompts[0].contains("Post-processing"),
        "новый носитель без контекста дедупа получает полный промпт"
    );
}

#[tokio::test]
async fn analyst_wave_respawns_dead_master_session_1607() {
    // Мёртвая мастер-сессия (#1607): волна спавнит новую сессию,
    // привязка перезаписывается (старая не гасится — статус-кво).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_dead", &flash_raw(), "/tmp/checkout");
    let fake = FakeSessions::new();
    fake.dead_sessions.lock().unwrap().push("ses_dead".into());
    let sessions = Arc::new(fake);
    let (u, _) = analyst_uc(
        vec![titled(71, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "мёртвая мастер-сессия — пересоздание");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 1, "один спавн");
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "новая сессия — на модели карты"
    );
    let bound = state
        .master_binding("analyst", "p")
        .expect("привязка перезаписана");
    assert_eq!(bound.0, "ses_1", "привязка указывает на новую сессию");
    assert_eq!(bound.1.as_str(), &common_raw(), "модель рождения записана");
}

#[tokio::test]
async fn reviewer_respawns_dead_master_session() {
    // #1634 срез 2: мертвая привязка — create + перезапись привязки.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_old".into());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1, "один спавн");
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка жива");
    assert_eq!(bound.0, "ses_1", "привязка перезаписана на новую сессию");
    assert_ne!(bound.0, "ses_old");
}

#[tokio::test]
async fn dead_respawn_cancelled_when_serve_lists_session() {
    // проба лжёт (404 живому ходу, serve-шторм 13.11): сессия числится
    // в списке исполнителя — респавн отменён (#1072 → #1163)
    let mut t = task(54, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_lie_54").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((54, Status::InProgress));
    let sessions = FakeSessions::with_env_session("ses_lie_54", "/tmp/env/54", "", "", 2000);
    let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, sessions, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_lie_54".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "респавн живой (по second source) сессии не состоялся"
    );
    assert_eq!(out.wakeups_deferred, 0);
    assert_eq!(out.spawns_done, 0);
}

#[tokio::test]
async fn respawn_not_held_by_cooldown_attention_speed() {
    // кулдаун-ЧЕК на респавн не вешается (#1163): он замедлял бы
    // attention-механику (луп-гвард эскалирует час вместо ~15 мин).
    // Свежий mark_spawn respawn не держит — спавн идёт, mark обновляется
    // (единый учёт темпа слота: plain-путь держит по нему спавн).
    let mut t = task(55, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_55").unwrap(),
    );
    t.apply_fields(f);
    let inner = MemStateInner {
        spawn_ms: vec![(55, Slot::Dev, 2000)], // только что спавнились
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((55, Status::InProgress));
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![t],
        PrState::Missing,
        FakeSessions::new(),
        state.clone(),
    );
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_55".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.spawns_done, 1,
        "респавн мёртвой сессии не замедлен кулдауном"
    );
    assert_eq!(out.wakeups_deferred, 0);
    let marks = state.0.lock().unwrap().spawn_ms.clone();
    assert!(
        marks.iter().any(|(n, s, _)| *n == 55 && *s == Slot::Dev),
        "респавн заряжает mark_spawn: {marks:?}"
    );
}

#[tokio::test]
async fn orphan_deleted_when_set_session_fails() {
    // спавн состоялся, запись ячейки упала: сеанс гасится — иначе живой
    // сеанс вне ячейки вечно держит гард, а будить его некому (#1163)
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task(58, Status::InProgress)]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: true,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 1, "отказ записи ячейки виден");
    assert_eq!(out.spawns_done, 0);
    let deleted = sessions.deleted.lock().unwrap();
    assert!(
        deleted.len() >= 2,
        "гасятся и work-сирота, и bootstrap: {deleted:?}"
    );
}

#[tokio::test]
async fn orphan_deleted_when_prompt_fails() {
    // промпт не дошёл: сессия без промпта — мусор, гасится симметрично
    // bootstrap-зачистке (#1163)
    let sessions = FakeSessions {
        prompt_fails: true,
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        ..FakeSessions::new()
    };
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![task(59, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 1);
    assert_eq!(out.spawns_done, 0);
    let deleted = sessions.deleted.lock().unwrap();
    assert!(
        deleted.iter().any(|d| d.starts_with("ses_")),
        "work-сессия без промпта удалена: {deleted:?}"
    );
}

#[tokio::test]
async fn dead_respawn_held_when_orphan_in_env() {
    // ревью Common-2: сеанс ячейки мёртв по-настоящему (вне списка), но
    // в env строки живёт сирота из crash-окна — респавн держится env-гардом
    let mut t = task(60, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_60").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((60, Status::InProgress));
    let sessions = FakeSessions::with_env_session("ses_orphan_60", "/tmp/env/60", "", "", 2000);
    let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, sessions, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_60".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "респавн поверх живой сироты env не состоялся"
    );
    assert_eq!(
        out.held_live, 1,
        "env-гард держит и считает hold на респавне"
    );
    assert_eq!(out.wakeups_deferred, 0);
}

#[tokio::test]
async fn strict_scan_down_dead_respawn_held() {
    // инверсия деградации на respawn-пути (#1263): скан недоступен —
    // second source и env-гард не оцениваются вовсе, респавн держится
    // слепотой до восстановления скана (probe-лжец без списка не решает)
    let mut t = task(62, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_62").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((62, Status::InProgress));
    let mut sessions = FakeSessions::new();
    sessions.list_fails = true;
    let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, sessions, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_62".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.spawns_done, 0,
        "слепой респавн невозможен — hold (#1263)"
    );
    assert_eq!(out.held_blind, 1);
    assert_eq!(out.held_live, 0);
}

#[tokio::test]
async fn blind_scan_test_respawn_over_live_sister_holds() {
    // #1263 (красный на pre-fix): список исполнителя недоступен, probe
    // лжёт Dead, в env строки жива сестра (tester) — респавн поверх неё
    // = класс инцидента #1241 (пять сессий в одном env). Инвариант:
    // спавн преемника при живой сестре невозможен — hold без спавна.
    let mut t = task(63, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_dead_63").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().statuses.push((63, Status::Testing));
    let mut sessions =
        FakeSessions::with_env_session("ses_sister_63", "/tmp/env/63", "tester", "", 2000);
    sessions.list_fails = true;
    let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, sessions, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_63".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "респавн тест-слота поверх живой сестры при слепом скане невозможен (#1263)"
    );
    assert_eq!(out.held_blind, 1, "слепой hold считается отдельно");
}

#[tokio::test]
async fn blind_scan_respawn_holds_for_every_stage_slot() {
    // матрица слотов (#1263, ревью Low): инвариант «спавн преемника при
    // живой сестре невозможен» слот-генеричен — Design/Dev (деф-семья),
    // план/результат-ревью и тест (именованные); слепой респавн держится
    // на каждом статусном пути
    let cases = [
        (Status::Design, Slot::Design, ""),
        (Status::InProgress, Slot::Dev, ""),
        (Status::ReviewPlan, Slot::PlanReview, "plan-reviewer"),
        (
            Status::ReviewResult,
            Slot::ResultReview,
            "code-quality-reviewer",
        ),
        (Status::Testing, Slot::Test, "tester"),
    ];
    for (i, (status, slot, agent)) in cases.iter().enumerate() {
        let n = 70 + i as u64;
        let mut t = task(n, *status);
        let mut f = TaskFields::default();
        f.set_session(
            *slot,
            uwuwu_domain::SessionRef::parse(&format!("ses_dead_{n}")).unwrap(),
        );
        t.apply_fields(f);
        let state = Arc::new(MemState(Mutex::default()));
        state.0.lock().unwrap().statuses.push((n, *status));
        let mut sessions = FakeSessions::with_env_session(
            &format!("ses_sister_{n}"),
            &format!("/tmp/env/{n}"),
            agent,
            "",
            2000,
        );
        sessions.list_fails = true;
        let (u, _, sessions, _) = usecase_with_sessions(vec![t], PrState::Missing, sessions, state);
        sessions
            .dead_sessions
            .lock()
            .unwrap()
            .push(format!("ses_dead_{n}"));
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert!(
            sessions.spawned.lock().unwrap().is_empty(),
            "слот {slot:?}: слепой респавн поверх живой сестры невозможен (#1263)"
        );
        assert_eq!(out.held_blind, 1, "слот {slot:?}: слепой hold посчитан");
    }
}

#[tokio::test]
async fn blind_hold_charges_no_state_recovery_respawn_passes() {
    // Пин тестировщика #1263 (клейм плана фикса: «луп-гвард и кулдаун на
    // hold не заряжаются — персистенция только при реальном спавне»).
    // Три слепых тика не пишут ни петлю, ни кулдаун; тик возврата
    // исполнителя респавнит строку без эскалации в Needs attention.
    // e2e-фаза 6 доказывает возврат только на plain-пути, этот пин
    // закрывает respawn-путь.
    let mk = || {
        let mut t = task(79, Status::Testing);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Test,
            uwuwu_domain::SessionRef::parse("ses_dead_79").unwrap(),
        );
        t.apply_fields(f);
        t
    };
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().statuses.push((79, Status::Testing));

    // Фаза слепоты: список-отказ — hold на каждом тике
    let mut blind = FakeSessions::new();
    blind.list_fails = true;
    let (u, _, blind, _) =
        usecase_with_sessions(vec![mk()], PrState::Missing, blind, state.clone());
    blind
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_79".into());
    for i in 0..3 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.held_blind, 1, "тик {i}: слепой hold");
        assert_eq!(out.spawns_done, 0, "тик {i}: слепой спавн невозможен");
    }
    {
        let st = state.0.lock().unwrap();
        assert!(
            st.loops.iter().all(|(n, _, _, _)| *n != 79),
            "слепые hold'ы не заряжают луп-гвард"
        );
        assert!(
            st.spawn_ms.iter().all(|(n, _, _)| *n != 79),
            "слепые hold'ы не заряжают кулдаун"
        );
    }

    // Тик возврата: список жив, мёртвая сессия вне списка (second source
    // молчит), сестры нет — респавн проходит, эскалации нет
    let healthy = FakeSessions::new();
    let (u2, _, healthy, _) =
        usecase_with_sessions(vec![mk()], PrState::Missing, healthy, state.clone());
    healthy
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_79".into());
    let out = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        !healthy.spawned.lock().unwrap().is_empty(),
        "после слепых hold'ов респавн на возврате исполнителя проходит (#1263)"
    );
    assert_eq!(out.attention_flagged, 0, "hold'ы не эскалировали петлю");
    assert_eq!(out.held_blind, 0);
}

#[tokio::test]
async fn low_complexity_lost_resurrection_passes_peak() {
    // #1689: resurrection потерянной сессии ревьювера low тоже идёт
    // через отфильтрованный пик-гейт (третий переписанный гейт).
    for (number, priority, complexity) in [
        (45, Priority::Medium, uwuwu_domain::Complexity::Low),
        (46, Priority::High, uwuwu_domain::Complexity::Regular),
    ] {
        let session = format!("ses_rev_lost_{number}");
        let mut row = plan_review_task(number, &session);
        row.set_priority(priority);
        row.set_complexity(complexity);
        let sessions = FakeSessions::new();
        sessions.prompt_lost.lock().unwrap().push(session.clone());
        let state = Arc::new(MemState::empty());
        state.mark_spawn("Задачи uwuwu", number, Slot::PlanReview, 500);
        state.set_last_seen_status("Задачи uwuwu", number, Status::ReviewPlan);
        let (u, _, _sessions, _) = fixture_usecase_with_models(
            vec![row],
            vec![CommentRef {
                id: "c1".into(),
                created_ms: 3000,
                body: "доставка потеряна".into(),
            }],
            state,
            Arc::new(PeakClock),
            sessions,
            explicit_models(),
        );

        let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

        assert_eq!(out.lost_deferred, 0, "{number}: resurrection не отложена");
        assert_eq!(out.spawns_done, 1, "{number}: resurrect-спавн состоялся");
    }
}

#[tokio::test]
async fn cup_preempted_victim_respawns_when_slot_frees() {
    // Пин resume-пути: слот освободился (прочие активы ушли с исполнителя)
    // — жертва возобновляется штатным respawn'ом в тот же task-env
    let v1 = row_with_session(1, "ses_v1", Priority::Low);
    let v2 = row_with_session(2, "ses_v2", Priority::Low);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, board, sessions, _) = usecase(vec![v1, v2, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    live_busy(&sessions, "ses_v2");
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.preempts, 1);
    // слоты свободны: обе старые сессии вне списка исполнителя (v1 —
    // гашение, v2 — завершилась между тиками), busy=0
    sessions
        .live
        .lock()
        .unwrap()
        .retain(|s| s.id != "ses_v1" && s.id != "ses_v2");
    {
        let mut dead = sessions.dead_sessions.lock().unwrap();
        dead.push("ses_v1".into());
        dead.push("ses_v2".into());
    }
    let out2 = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(
        out2.spawns_done, 2,
        "жертвы возобновились respawn'ом при свободных слотах"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("session#1=")),
        "ячейка жертвы перезаписана новой сессией"
    );
}

#[tokio::test]
async fn lost_session_desync_counts_and_parks_after_threshold_via_wakeup() {
    // T1 (#1288): сессия в списке исполнителя (десинк «в списке, но
    // доставка 404»), wakeup-промпт отклонён — респавн запрещён анти-дублем;
    // порог 3 неудач подряд → Needs attention
    let sessions = FakeSessions::new();
    sessions
        .prompt_lost
        .lock()
        .unwrap()
        .push("ses_dev_16".into());
    listed_sighting(&sessions, "ses_dev_16");
    let (u, board, sess) = lost_usecase(foreign_comment(), sessions, Arc::new(FixedClock));
    // тики 1–2: счётчик растёт, статус не тронут, спавнов нет
    for _ in 0..2 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.session_lost_flagged, 0, "парковка раньше порога");
        assert!(
            sess.spawned.lock().unwrap().is_empty(),
            "десинк: респавна нет"
        );
        assert!(!parked(&board), "до порога строка не паркуется");
    }
    // тик 3: порог достигнут — парковка с причиной
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.session_lost_flagged, 1, "парковка на пороге");
    assert!(parked(&board), "строка в Needs attention после порога");
    assert!(
        sess.spawned.lock().unwrap().is_empty(),
        "анти-дубль: сессия в списке — respawn запрещён"
    );
}

#[tokio::test]
async fn lost_session_resurrects_then_respawn_loop_guard_parks() {
    // T2 (#1288, красный тест BDD): mock-исполнитель create → ok,
    // prompt → 404. Сессии ячейки нет в списке (потеря подтверждена
    // исполнителем) → resurrection каждый тик; свежие сессии тоже 404-ит
    // (сирота-путь), попытки считает луп-гвард домена — на 5-м тике
    // «Респавн-петля» → Needs attention
    let mut sessions = FakeSessions::new();
    sessions.prompt_lost_all = true;
    let (u, board, sess) = lost_usecase(foreign_comment(), sessions, Arc::new(FixedClock));
    // тик 1: resurrection предпринята (create ok, свежая сессия 404-ит —
    // сирота-делит), завершённого спавна нет
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "спавн не завершается: промпт 404");
    assert!(
        !sess.spawned.lock().unwrap().is_empty(),
        "resurrection предпринята: create прошёл"
    );
    assert!(
        !sess.deleted.lock().unwrap().is_empty(),
        "сирота-зачистка: недоставляемая свежая сессия гасится"
    );
    // тики 2–4: попытки продолжаются, парковки нет (луп-гвард ≤ 4)
    for _ in 0..3 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(
            out.session_lost_flagged, 0,
            "lost-счётчик не считает сироту-путь"
        );
        assert!(!parked(&board), "луп-гвард ещё не на потолке");
    }
    // тик 5: луп-гвард >4 — «Респавн-петля» → Needs attention
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(parked(&board), "луп-гвард респавнов паркует на 5-м тике");
}

#[tokio::test]
async fn lost_session_desync_parks_via_stall_soft_ping() {
    // T5 (#1288, сталл-ветка): без свежих foreign-комментов (wakeup молчит),
    // idle-сессия, тишина ≥ soft-порога — мягкий сталл-пинг отклонён 404.
    // Та же маршрутизация: счётчик → порог 3 → Needs attention
    let mut sessions = FakeSessions::new();
    sessions
        .prompt_lost
        .lock()
        .unwrap()
        .push("ses_dev_16".into());
    sessions.activity_ms = Some(0);
    sessions.idle_reply = true;
    listed_sighting(&sessions, "ses_dev_16");
    let (u, board, sess) = lost_usecase(Vec::new(), sessions, Arc::new(LostClock));
    for _ in 0..2 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.session_lost_flagged, 0, "парковка раньше порога");
        assert!(
            sess.spawned.lock().unwrap().is_empty(),
            "десинк: респавна нет"
        );
    }
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(parked(&board), "сталл-ветка паркует по тому же порогу");
}

#[tokio::test]
async fn transient_delivery_failure_still_retries_without_escalation() {
    // T3 (#1288): временный отказ доставки (не 404) — ретрай как раньше:
    // без эскалации и без respawn, серия попыток продолжается
    let mut sessions = FakeSessions::new();
    sessions.prompt_fails = true;
    let (u, board, sess) = lost_usecase(foreign_comment(), sessions, Arc::new(FixedClock));
    for _ in 0..4 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.session_lost_flagged, 0, "временный отказ не паркует");
        assert!(
            sess.spawned.lock().unwrap().is_empty(),
            "временный отказ не респавнит"
        );
        assert!(!parked(&board));
    }
    assert_eq!(
        sess.switched.lock().unwrap().len(),
        4,
        "доставка ретраится каждым тиком как раньше (пин агента перед ходом)"
    );
}

#[tokio::test]
async fn busy_session_gets_no_delivery_and_is_never_counted_lost() {
    // T4 (#1288): busy-сессия (ход в полёте) доставок не получает —
    // свежая активность новее коммента, счётчик потери не заводится
    let mut sessions = FakeSessions::new();
    sessions.activity_ms = Some(5000);
    sessions.busy_ids.lock().unwrap().push("ses_dev_16".into());
    listed_sighting(&sessions, "ses_dev_16");
    let (u, board, sess) = lost_usecase(foreign_comment(), sessions, Arc::new(FixedClock));
    for _ in 0..3 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.session_lost_flagged, 0);
        assert!(!parked(&board));
    }
    assert!(
        sess.prompts.lock().unwrap().is_empty(),
        "busy-сессии доставок нет"
    );
}

#[tokio::test]
async fn dead_probe_with_fresh_404s_resurrects_once_per_tick_and_parks_on_fifth() {
    // Ревью раунда 1 (#1288): проба Dead + 404 промптов свежих спавнов —
    // отказ respawn_dead_stage в Dead-ветке не возвращается в
    // маршрутизацию (анти-ре-энтри): одна resurrection-попытка за тик
    // (bootstrap+рабочая); луп-гвард считает respawn-попытки — парковка
    // после 5-й (тик 1 — kick_unfreeze, попытки с тика 2)
    let mut sessions = FakeSessions::new();
    sessions.prompt_lost_all = true;
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dev_16".into());
    let (u, board, sess) = lost_usecase(Vec::new(), sessions, Arc::new(FixedClock));
    // тик 1: kick_unfreeze — мёртвая дев-сессия снимается (#397), plain
    // spawn предпринят и отклонён 404
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 1, "plain spawn тика 1 отклонён 404");
    // тики 2–5: dead-respawn-попытки (ровно одна за тик), луп-гвард ≤ 4
    for tick in 2..=5 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(
            out.session_lost_flagged, 0,
            "не десинк-класс: сессии нет в списке"
        );
        assert_eq!(
            sess.spawned.lock().unwrap().len(),
            2 * tick,
            "ровно одна попытка за тик (bootstrap+рабочая), без повторного входа"
        );
        assert!(!parked(&board), "луп-гвард ≤ 4 — парковки нет (тик {tick})");
    }
    // тик 6: пятая respawn-попытка — луп-гвард >4 → «Респавн-петля»
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(parked(&board), "луп-гвард паркует после 5 respawn-попыток");
}

// ——— Матрица e2e-семантики «peak × ребут × приоритеты» (#1310) ———
// Сценарий владельца (18.11): пик-окно, ребут ноды и приоритеты сходятся
// в одном контуре — конвейер переживает комбинацию без потери отложенных
// спавнов и без ложных сталлов. Якоря семантики: Design Spec UC-05,
// AGENTS peak-клауза, ADR-034/044/101/107, #1300, #1259. Факт кода
// (ревизия развилки V4): deferred-носителя нет — гейт пересчитывается
// временем каждого тика; персистентный TickStateStore deferred не держит.

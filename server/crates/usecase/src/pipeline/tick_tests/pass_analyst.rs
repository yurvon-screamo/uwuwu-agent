//! Волна аналитика: мастер-сессии, адмиссия, каденс.

use super::*;

#[tokio::test]
async fn analyst_multiboard_waves_run_over_cap() {
    // #2112: волны аналитики идут поверх капа — при busy == cap−1 вторая
    // доска не ждёт свободного слота, а спавнит свою волну в том же тике.
    // Разные проекты — разные мастер-привязки (конфиг не принимает дубль
    // имени проекта), иначе вторая доска перезаписала бы привязку первой.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![
            titled(400, "заявка 1", Status::Analys),
            titled(401, "заявка 2", Status::Analys),
        ]),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "p1".into(),
                board: "B1".into(),
                checkout: "/checkout-1".into(),
            },
            AnalystBoard {
                project: "p2".into(),
                board: "B2".into(),
                checkout: "/checkout-2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 2, "обе доски спавнят волны поверх капа");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 2, "спавн обеих досок в одном тике");
    assert_eq!(specs[0].directory, "/checkout-1");
    assert_eq!(specs[1].directory, "/checkout-2");
}

#[tokio::test]
async fn analyst_wave_runs_when_cup_full() {
    // #2112: волна аналитики идёт поверх капа — полный кап не откладывает
    // ход; кулдауны и цикл-гвард строк заряжаются обычным спавном.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let (u, board) = analyst_uc_with_cup(
        vec![titled(300, "заявка на разбор", Status::Analys)],
        state.clone(),
        sessions.clone(),
        1,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "волна при полном капе всё равно спавнится");
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        1,
        "спавн одной сессии"
    );
    assert!(
        !state.0.lock().unwrap().analys_ms.is_empty(),
        "кулдаун строки заряжен спавном"
    );
    assert!(board.log.lock().unwrap().is_empty(), "статусы не тронуты");
}

#[tokio::test]
async fn analyst_wave_runs_despite_busy_analyst_second_turn() {
    // #2413: глобальный alive-гвард снят по слову владельца — аналитик
    // на 2+ ходе (wakeup, busy=true, финал уже был) волну больше не
    // блокирует; проекты не стопорят друг друга.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_analyst",
        "analyst",
        "succeeded",
        71_000,
        true,
    ));
    let (u, _) = analyst_uc_with_cup(
        vec![titled(301, "заявка на разбор", Status::Analys)],
        state,
        sessions.clone(),
        7,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "волна идёт поверх busy-аналитика (#2413)");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn analyst_wave_one_session_for_all_rows() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, board) = analyst_uc(
        vec![
            titled(1, "первая", Status::Analys),
            titled(2, "вторая", Status::Analys),
            titled(3, "уже в пайпе", Status::Todo),
        ],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "N строк Analys → одна сессия волны");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    let specs = sessions.specs.lock().unwrap();
    assert!(matches!(specs[0].agent, AgentSlot::Role(Agent::Analyst)));
    assert_eq!(
        specs[0].directory, "/tmp/checkout",
        "мастер-чекаут, без env"
    );
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "модель аналитика — карта сервера (#1154)"
    );
    assert_eq!(
        specs[0].variant.as_deref(),
        Some(variant_of(&common_raw()).as_str())
    );

    // Todo-строка мимо волны; обе Analys-строки в пачке, кулдауны заряжены
    let inner = state.0.lock().unwrap();
    assert_eq!(inner.analys_ms.len(), 2, "кулдауны только строк волны");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#")),
        "волна не двигает статусы сама"
    );
}

#[tokio::test]
async fn analyst_wave_reuses_live_master_session_1607() {
    // Мастер-сессия аналитика (#1607, срез 2б): волна едет промптом в
    // живую привязанную сессию — спавна нет, привязка не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &common_raw(), "/tmp/checkout");
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(70, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "reuse — не спавн: счётчик волн не растёт");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новых сессий нет"
    );
    assert!(
        sessions.specs.lock().unwrap().is_empty(),
        "спеков спавна нет"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "волна доставлена одним промптом");
    assert!(
        prompts[0].starts_with("ses_master|"),
        "волна едет в привязанную сессию: {prompts:?}"
    );
    assert!(
        prompts[0].contains("Analytics wave"),
        "промпт волны, не спавн-промпт стадии: {prompts:?}"
    );
    {
        let inner = state.0.lock().unwrap();
        assert_eq!(inner.analys_ms.len(), 1, "кулдаун волны заряжен");
    }
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(s, _, _)| s == "ses_master"),
        "привязка не переписана при reuse"
    );
}

#[tokio::test]
async fn analyst_wave_defers_on_unknown_master_session_1607() {
    // Liveness неизвестен (#1607): доска откладывается на тик — спавна
    // нет, кулдауны и цикл-гарды не заряжаются («failed spawn не заряжает»).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_ghost", &common_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.liveness_unknown = true;
    let sessions = Arc::new(fake);
    let (u, _) = analyst_uc(
        vec![titled(72, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "без зрения — ни спавна, ни reuse");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "сессий нет");
    assert!(sessions.prompts.lock().unwrap().is_empty(), "промптов нет");
    {
        let inner = state.0.lock().unwrap();
        assert!(inner.analys_ms.is_empty(), "кулдаун не заряжен отложкой");
    }
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(s, _, _)| s == "ses_ghost"),
        "привязка не тронута отложкой"
    );
}

#[tokio::test]
async fn analyst_master_switches_model_on_divergence_3125() {
    // Расхождение только по модели (#3125, владелец 26.12): живая сессия
    // свитчится на модель карты и волна едет в неё же — контекст
    // сохраняется, спавна нет. Прежнее поведение #1607 (пересоздание)
    // теряло мастер-сессию на каждой правке spawn_settings.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(73, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "смена модели — не спавн");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новой сессии нет"
    );
    assert!(
        sessions.specs.lock().unwrap().is_empty(),
        "спеков спавна нет"
    );
    let switched = sessions.switched_models.lock().unwrap().clone();
    assert!(
        switched.iter().any(|e| e.starts_with("ses_old|")),
        "живая сессия свитчена на модель карты: {switched:?}"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "волна доставлена одним промптом");
    assert!(
        prompts[0].starts_with("ses_old|"),
        "волна едет в ту же сессию: {prompts:?}"
    );
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(s, m, _)| s == "ses_old" && m == common_raw()),
        "привязка та же сессия, модель обновлена"
    );
    {
        let inner = state.0.lock().unwrap();
        assert_eq!(inner.analys_ms.len(), 1, "кулдаун волны заряжен");
    }
}

#[tokio::test]
async fn analyst_master_recreated_on_checkout_divergence_1607() {
    // Расхождение checkout (Low-1 р.4, прецедент ботов): каталог привязки
    // ≠ конфигу — пересоздание в актуальном каталоге.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst",
        "p",
        "ses_old",
        &flash_raw(),
        "/tmp/stale-checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(74, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "расхождение checkout — пересоздание");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(
        specs[0].directory, "/tmp/checkout",
        "новая сессия — в каталоге конфига"
    );
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(_, _, c)| c == "/tmp/checkout"),
        "checkout в привязке обновлён"
    );
}

#[tokio::test]
async fn analyst_wave_runs_despite_busy_analyst() {
    // Глобальный alive-гвард снят (#2413): живой busy-аналитик (ход в
    // полёте, хоть чужого проекта) волну НЕ блокирует — проекты не
    // стопорят друг друга; свой мастер — привязка/reuse ниже по тику.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::with_live("analyst"));
    sessions
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst".into());
    let (u, _) = analyst_uc(
        vec![titled(1, "a", Status::Analys)],
        state,
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "busy-аналитик волну больше не глушит (#2413)"
    );

    // живой ревьювер волну аналитика НЕ блокирует (парность ролей)
    let state2 = Arc::new(MemState(Mutex::default()));
    let sessions2 = Arc::new(FakeSessions::with_live("analyst-reviewer"));
    sessions2
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst-reviewer".into());
    let (u2, _) = analyst_uc(vec![titled(1, "a", Status::Analys)], state2, sessions2);
    assert_eq!(u2.tick().await.unwrap(), 1);
}

#[tokio::test]
async fn analyst_skips_cron_and_empty_titles() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![
            titled(1, "⏰ крон · ран", Status::Analys),
            titled(2, "", Status::Analys),
        ],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "⏰ и пустой тайтл — мимо волны");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_wave_ignores_agent_drafts() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(1, "черновик агента", Status::Draft)],
        state,
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "Draft не входит в волну аналитики"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_cooldown_holds_row() {
    let inner = MemStateInner {
        analys_ms: vec![("B".into(), 1, 2000)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(1, "свежая", Status::Analys)],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "кулдаун 15 минут держит строку");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_verdictless_waves_retry_without_escalation() {
    // Безвердиктная сессия аналитика: строка ретраится кулдауном волны,
    // ложной эскалации в Needs attention нет (цикл-гвард снесён #2969 —
    // кругов Analys↔Review Analys больше не существует).
    use std::sync::atomic::{AtomicU64, Ordering};
    struct AdvClock(AtomicU64);
    impl Clock for AdvClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![titled(1, "заявка", Status::Analys)]),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let clock = Arc::new(AdvClock(AtomicU64::new(2000)));
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: clock.clone(),
        models: Arc::new(crate::spawn_models::models_fixture()),
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };

    // четыре волны подряд (сессия аналитика гибнет без вердикта, строка
    // не двигается): ретраи едут в ту же мастер-сессию, спавн один.
    for i in 0..4 {
        let got = u.tick().await.unwrap();
        if i == 0 {
            assert_eq!(got, 1, "первая волна — спавн мастер-сессии");
        } else {
            assert_eq!(got, 0, "ретрай — reuse, не спавн (#1607)");
        }
        clock.0.fetch_add(16 * 60_000, Ordering::SeqCst); // кулдаун прошёл
    }
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        1,
        "одна мастер-сессия на все ретраи"
    );
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        4,
        "каждая волна доставлена промптом"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#1=")),
        "ложной эскалации нет — строка жива в Analys"
    );
}

#[tokio::test]
async fn analyst_failed_spawn_does_not_charge_cooldown() {
    // канон «failed spawn не заряжает»: сбой гейтвея не заряжает
    // кулдаун строки — волна ретраится следующим тиком
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _) = analyst_uc(
        vec![titled(1, "a", Status::Analys)],
        state.clone(),
        Arc::new(FailingCreate),
    );
    assert!(u.tick().await.is_err(), "гейтвей упал — тик с ошибкой");
    let inner = state.0.lock().unwrap();
    assert!(inner.analys_ms.is_empty(), "кулдаун не заряжен");
}

#[tokio::test]
async fn analyst_wave_per_board_own_checkout_and_project() {
    // R2-C3: чекаут/проект/методичка — своей доски, не первой строки волны
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            ("B1".into(), vec![titled(1, "проект-один", Status::Analys)]),
            ("B2".into(), vec![titled(2, "проект-два", Status::Analys)]),
        ],
        fail_reads: vec![],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "proj-1".into(),
                board: "B1".into(),
                checkout: "/checkout-1".into(),
            },
            AnalystBoard {
                project: "proj-2".into(),
                board: "B2".into(),
                checkout: "/checkout-2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(MemState(Mutex::default())),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    assert_eq!(u.tick().await.unwrap(), 2, "по сессии на доску");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs[0].directory, "/checkout-1");
    assert_eq!(specs[1].directory, "/checkout-2");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(prompts[0].contains("proj-1"), "{}", prompts[0]);
    assert!(prompts[0].contains("#1"));
    assert!(prompts[1].contains("proj-2"), "{}", prompts[1]);
    assert!(prompts[1].contains("#2"));
}

/// #1619: волна аналитики знает про owner_answer — у неё свой промпт,
/// мимо spawn_prompt; без клаузы ответ через чат снова упрётся в гард.
#[test]
fn analyst_wave_prompts_teach_owner_answer() {
    let task = Task::new(9, "t".into(), Status::Analys);
    let prompts = [(
        "analyst",
        crate::pipeline::analyst::analyst_prompt("p", &[&task]),
    )];
    for (name, prompt) in prompts {
        assert!(
            prompt.contains("owner_answer"),
            "{name}: клауза #1619 потеряна: {prompt}"
        );
        assert!(
            prompt.contains("verbatim"),
            "{name}: ответ должен быть дословным: {prompt}"
        );
        // #2788: канон релея — фрагмент, ветки (б)/(в), без старого пре-поста.
        for fragment in [
            "the server itself posts the reply verbatim",
            "do not post your own copy",
            "NOT relayed",
            "you record as a comment in the user channel as before",
        ] {
            assert!(
                prompt.contains(fragment),
                "{name}: волна потеряла канон релея «{fragment}»: {prompt}"
            );
        }
        assert!(
            !prompt.contains("body/thread") && !prompt.contains("body or thread"),
            "{name}: волна вернула пре-пост: {prompt}"
        );
    }
}

#[tokio::test]
async fn analyst_wave_orders_by_priority() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let mut low = titled(1, "низкий", Status::Analys);
    low.set_priority(uwuwu_domain::Priority::Low);
    let mut high = titled(2, "высокий", Status::Analys);
    high.set_priority(uwuwu_domain::Priority::High);
    let (u, _) = analyst_uc(vec![low, high], state, sessions.clone());
    u.tick().await.unwrap();

    // порядок пачки: high раньше low в промпте
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 1);
    let prompts = sessions.prompts.lock().unwrap();
    let p = &prompts[0];
    assert!(
        p.find("#2").unwrap() < p.find("#1").unwrap(),
        "high раньше low: {p}"
    );
}

/// #3025: мастер-сессия аналитика в usage-лимите (терминальный отказ
/// моложе TTL, не superseded) — волна промпт не пингует и кулдаун строк
/// не заряжает (ночной журнал: 9 одинаковых 1308 с каденсом тика).
#[tokio::test]
async fn analyst_wave_skips_master_in_usage_limit_3025() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &common_raw(), "/tmp/checkout");
    let sessions = Arc::new(FakeSessions::new());
    *sessions.turn_probe.lock().unwrap() = Some(crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: "provider.quota".into(),
            status: Some(429),
            message:
                "{\"error\":{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour\"}}"
                    .into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(1500),
    });
    let (u, _) = analyst_uc(
        vec![titled(71, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "волна пропущена без спавна");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промпта в лимитную мастер-сессию нет: {:?}",
        sessions.prompts.lock().unwrap()
    );
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новой сессии не создано"
    );
    {
        let inner = state.0.lock().unwrap();
        assert!(
            inner.analys_ms.is_empty(),
            "кулдаун строки не заряжен — следующий тик пересмотрит"
        );
    }
}

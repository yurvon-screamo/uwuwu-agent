//! Пик-окна: отложенные спавны и приоритеты (#1680), дрим-действия (#2113).

use super::*;

/// #2113: часы дримера идут по его модели. Часы из PeakClock дают now_ms
/// слишком маленький для idle-порога 30 мин — свой эквивалент на DREAM_NOW.
struct DreamPeakClock;
impl Clock for DreamPeakClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 400,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        DREAM_NOW
    }
}

/// Вне окна: тот же момент суток, 19:00 UTC (окно заканчивается в 10:00).
struct DreamOffPeakClock;
impl Clock for DreamOffPeakClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 1140,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        DREAM_NOW
    }
}

fn dreamer_peak_window() -> PeakWindow {
    PeakWindow {
        enabled: true,
        start_min: 360,
        end_min: 600,
    }
}

/// #2113: в пике не спавнится новый носитель и не будится существующий —
/// оба дрим-действия откладываются, watermark не пишется.
#[tokio::test]
async fn dreamer_defers_spawn_and_wakeup_in_peak_2113() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = DreamerUseCase {
        clock: Arc::new(DreamPeakClock),
        peak: dreamer_peak_window(),
        models: glm_models(), // явная модель целевого провайдера, не канон-алиас
        ..dreamer_uc(state.clone(), sessions.clone(), 7)
    };
    assert_eq!(u.tick().await.unwrap(), 0, "спавн дримера в пике отложен");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "носитель не создан"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промпт не ушёл"
    );
    assert!(state.dreamer_mark("ses_target").is_none());

    // revival с живым линком: wakeup тоже держится окном
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let u = DreamerUseCase {
        clock: Arc::new(DreamPeakClock),
        peak: dreamer_peak_window(),
        models: glm_models(),
        ..dreamer_uc(state, sessions.clone(), 7)
    };
    assert_eq!(u.tick().await.unwrap(), 0, "wakeup дримера в пике отложен");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "повторный промпт в пике не ушёл"
    );
}

/// Отложенный дрим не теряется: после конца окна тот же кандидат
/// обрабатывается на первом же тике (#1310-семейство «дефер — не отмена»).
#[tokio::test]
async fn dreamer_deferred_in_peak_runs_after_window_2113() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let in_peak = DreamerUseCase {
        clock: Arc::new(DreamPeakClock),
        peak: dreamer_peak_window(),
        models: glm_models(),
        ..dreamer_uc(state.clone(), sessions.clone(), 7)
    };
    assert_eq!(in_peak.tick().await.unwrap(), 0);
    assert!(state.dreamer_mark("ses_target").is_none());

    let after_window = DreamerUseCase {
        clock: Arc::new(DreamOffPeakClock),
        peak: dreamer_peak_window(),
        models: glm_models(),
        ..dreamer_uc(state.clone(), sessions.clone(), 7)
    };
    assert_eq!(
        after_window.tick().await.unwrap(),
        1,
        "дрим выехал после окна"
    );
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1, "носитель создан");
}

/// Пик держит только целевую модель (peak_applies): явная модель чужого
/// провайдера не останавливается окном. Тест не зависит от раскладки алиасов.
#[tokio::test]
async fn dreamer_off_provider_runs_in_peak_2113() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = DreamerUseCase {
        clock: Arc::new(DreamPeakClock),
        peak: dreamer_peak_window(),
        models: Arc::new(
            crate::spawn_models::SpawnModels::from_config(
                &std::collections::HashMap::from([
                    ("flash".to_string(), "off-peak/flash#high".to_string()),
                    ("common".to_string(), "off-peak/flash#high".to_string()),
                    ("smart".to_string(), "off-peak/flash#high".to_string()),
                ]),
                &std::collections::HashMap::from([
                    ("default".to_string(), "flash".to_string()),
                    ("developer".to_string(), "flash".to_string()),
                    ("analyst".to_string(), "flash".to_string()),
                    ("tester".to_string(), "flash".to_string()),
                    ("plan-reviewer".to_string(), "flash".to_string()),
                    ("code-quality-reviewer".to_string(), "flash".to_string()),
                    ("test-reviewer".to_string(), "flash".to_string()),
                    ("analyst-reviewer".to_string(), "flash".to_string()),
                    ("dreamer".to_string(), "flash".to_string()),
                ]),
                "zai-coding-plan",
            )
            .expect("карта валидна"),
        ),
        ..dreamer_uc(state, sessions.clone(), 7)
    };
    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "чужой провайдер в пике работает"
    );
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn glm_medium_spawn_defers_in_peak_1824() {
    // #1824: peak-гейт держит medium-спавн этапа на GLM. После #1919 flash
    // (developer) ушёл на opencode-go — тест использует явную glm-карту.
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, _, _) = fixture_usecase_with_models(
        vec![medium_design(900)],
        Vec::new(),
        state,
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 1, "GLM-этап откладывается окном");
    assert_eq!(out.spawns_done, 0, "GLM-этап не спавнится в окне");
}

/// #2738: пик-фолбэк — этап целевого провайдера в окне спавнится на
/// фолбэк-модели алиаса вместо defer; рабочая сессия рождается
/// именно на ней.
#[tokio::test]
async fn peak_spawn_uses_alias_fallback_instead_of_defer_2738() {
    let raws: std::collections::HashMap<String, String> = [
        ("flash", flash_raw()),
        ("common", common_raw()),
        ("smart", peak_raw()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let fallbacks: std::collections::HashMap<String, String> = [("smart", common_raw())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| (key, alias.as_str().to_string()))
        .collect();
    let models = Arc::new(
        crate::spawn_models::SpawnModels::from_config_with_fallbacks(
            &raws,
            &fallbacks,
            &assignments,
            PEAK_PROVIDER,
        )
        .expect("карта с фолбэком валидна"),
    );
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![task(900, Status::ReviewPlan)],
        Vec::new(),
        state,
        Arc::new(PeakClock),
        FakeSessions::new(),
        models,
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 0, "в пике defer нет — есть фолбэк");
    assert_eq!(out.spawns_done, 1, "этап заспавнился в окне");
    let specs = sessions.specs.lock().unwrap();
    let work: Vec<_> = specs.iter().filter(|s| !s.bootstrap).collect();
    assert_eq!(work.len(), 1, "рабочая сессия одна");
    assert_eq!(
        work[0].model.id(),
        "common-model",
        "сессия рождена на фолбэк-модели алиаса smart"
    );
    assert_eq!(work[0].model.provider(), "test");
}

/// #2739: живая сессия после двух подряд 429 доставки актуализируется
/// на фолбэк-модель алиаса; доставка проходит, streak сброшен.
#[tokio::test]
async fn live_session_falls_back_after_repeated_429_2739() {
    let raws: std::collections::HashMap<String, String> = [
        ("flash", flash_raw()),
        ("common", common_raw()),
        ("smart", peak_raw()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let fallbacks: std::collections::HashMap<String, String> = [("flash", common_raw())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| (key, alias.as_str().to_string()))
        .collect();
    let models = Arc::new(
        crate::spawn_models::SpawnModels::from_config_with_fallbacks(
            &raws,
            &fallbacks,
            &assignments,
            PEAK_PROVIDER,
        )
        .expect("карта с фолбэком валидна"),
    );
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(36, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::Medium);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_live").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions::new();
    sessions
        .prompt_rate_limited_times
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "свежий коммент".into(),
        }],
        state,
        Arc::new(PeakClock),
        sessions,
        models,
    );
    let switched_to_fallback = |sessions: &Arc<FakeSessions>| {
        sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.contains("common-model"))
            .count()
    };
    let out1 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out1.wakeups, 0, "первый 429: доставка не прошла");
    assert_eq!(switched_to_fallback(&sessions), 0, "порог не достигнут");
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "второй 429: доставка не прошла");
    assert_eq!(switched_to_fallback(&sessions), 0, "фолбэк ещё не применён");
    let out3 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out3.wakeups, 1, "третий тик: доставка на фолбэке прошла");
    assert_eq!(
        switched_to_fallback(&sessions),
        1,
        "сессия актуализирована на фолбэк-модель алиаса"
    );
}

/// Часы вне пик-окна с тем же now_ms, что у PeakClock (свежесть
/// комментов в wakeup-сценариях идентична).
struct OffPeakWakeClock;
impl Clock for OffPeakWakeClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 1140,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        2000
    }
}

fn peak_live_fallback_models() -> Arc<crate::spawn_models::SpawnModels> {
    let raws: std::collections::HashMap<String, String> = [
        ("flash", flash_raw()),
        ("common", common_raw()),
        ("smart", peak_raw()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let fallbacks: std::collections::HashMap<String, String> = [("smart", common_raw())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    // developer — на smart: Dev-слот идёт проторённым wakeup-путём
    // (medium_wakeup_deferred_in_peak), ревью-слоты в фикстуре wakeup
    // не достигают без доводки sighting'ов.
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| {
            let alias = if key == "developer" {
                crate::model_aliases::ModelAlias::Smart
            } else {
                alias
            };
            (key, alias.as_str().to_string())
        })
        .collect();
    Arc::new(
        crate::spawn_models::SpawnModels::from_config_with_fallbacks(
            &raws,
            &fallbacks,
            &assignments,
            PEAK_PROVIDER,
        )
        .expect("карта с фолбэком валидна"),
    )
}

fn plan_review_live_task() -> Task {
    let mut t = task(37, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::Medium);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_plan_live").unwrap(),
    );
    t.apply_fields(f);
    t
}

fn fresh_comment() -> CommentRef {
    CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "c1".into(),
        created_ms: 3000,
        database_id: None,
        body: "свежий коммент".into(),
    }
}

/// #2741: живая сессия в пик-окне не ждёт конца окна —
/// wakeup актуализирует её на фолбэк-модель и доставляет промпт.
#[tokio::test]
async fn live_review_session_switches_to_fallback_in_peak_2741() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![plan_review_live_task()],
        vec![fresh_comment()],
        state,
        Arc::new(PeakClock),
        FakeSessions::new(),
        peak_live_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "в пике доставка прошла на фолбэке");
    assert_eq!(out.wakeups_deferred, 0, "defer в пик-окне не случилось");
    let switched = sessions.switched_models.lock().unwrap();
    assert!(
        switched
            .iter()
            .any(|entry| entry.contains("ses_plan_live|test/common-model#high")),
        "сессия актуализирована на фолбэк-модель: {switched:?}"
    );
}

/// #2741 обратное направление: вне окна актуализация целит основную
/// модель — сессия, ушедшая на фолбэк в пик (или по 429), вернётся
/// на основную следующим wakeup'ом.
#[tokio::test]
async fn live_review_session_actualizes_to_main_off_peak_2741() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![plan_review_live_task()],
        vec![fresh_comment()],
        state,
        Arc::new(OffPeakWakeClock),
        FakeSessions::new(),
        peak_live_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "вне окна доставка штатная");
    let switched = sessions.switched_models.lock().unwrap();
    assert!(
        switched
            .iter()
            .any(|entry| entry.contains("ses_plan_live|zai-coding-plan/glm-test#high")),
        "цель актуализации — основная модель: {switched:?}"
    );
    assert!(
        !switched.iter().any(|entry| entry.contains("common-model")),
        "фолбэк вне окна не применяется: {switched:?}"
    );
}

#[tokio::test]
async fn medium_wakeup_deferred_in_peak() {
    // UC-05/#1200: пик держит будильник не-high строки — prompt не уходит,
    // коммент копится (last_comment_id не пишется), доставка после окна
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(34, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::Medium);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_live").unwrap(),
    );
    t.apply_fields(f);
    let (u, _, sessions, _) = peak_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "свежий коммент".into(),
        }],
        state,
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "не-high в пике не будится"
    );
    assert_eq!(out.wakeups_deferred, 1);
    assert_eq!(out.wakeups, 0);
}

#[tokio::test]
async fn high_wakeup_passes_peak() {
    // канон UC-05: high продолжают работать — будильник high в окне доставляется
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(35, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::High);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_high").unwrap(),
    );
    t.apply_fields(f);
    let (u, _, sessions, _) = peak_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "свежий коммент".into(),
        }],
        state,
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "high будится в пике");
    assert!(!sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn medium_respawn_deferred_in_peak() {
    // #1161-класс: мёртвая stage-сессия не-high в окне — респавн отложен
    let mut t = task(36, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::Medium);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_36").unwrap(),
    );
    t.apply_fields(f);

    // тот же раунд (статус не менялся) — путь чистого respawn, без kick-ветки
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((36, Status::InProgress));
    let (u, _, sessions, _) = peak_usecase(vec![t], Vec::new(), state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_36".into());
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "не-high в пике не респавнится"
    );
    assert_eq!(out.wakeups_deferred, 1);
}

#[tokio::test]
async fn high_respawn_passes_peak() {
    // high в пике респавнится (байпас), CUP свободен
    let mut t = task(38, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::High);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_38").unwrap(),
    );
    t.apply_fields(f);

    // тот же раунд — путь чистого respawn
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((38, Status::InProgress));
    let (u, _, sessions, _) = peak_usecase(vec![t], Vec::new(), state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_38".into());
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    // респавн — фактический спавн: счёт в spawns_done, сессия создана
    assert_eq!(out.spawns_done, 1, "high-респавн в пике проходит");
    assert_eq!(out.wakeups, 0);
    assert!(!sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_compact_defers_in_peak_window_1661() {
    // Пик откладывает привязку целевого провайдера (#1680, UC-05): ни
    // адмиссии, ни метки коулдауна — ретрай возможен сразу после окна.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &peak_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = AnalystUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: vec![],
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        }),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(PeakCompactClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        peak: PeakWindow {
            enabled: true,
            start_min: 360,
            end_min: 600,
        },
        compact: Some(compact_policy_1607()),
    };
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "пик-окно — адмиссий нет"
    );
    assert_eq!(
        state.master_compact_ms("analyst", "p"),
        0,
        "отложка метку не ставит"
    );
}

#[tokio::test]
async fn compact_pass_peak_defers_only_target_provider_1661() {
    // Мерж master (#1680) перенёс пик-гейт в общее ядро: после разбора
    // модели окно держит только zai-coding-plan, чужие провайдеры идут
    // без отложки. Пин ловит снятие `peak_applies` в CompactPass::run().
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "a", "ses_glm", &peak_raw(), "/tmp/checkout");
    state.set_master_binding("analyst", "b", "ses_common", &common_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_glm".into(), 90.0);
    fake.usage.lock().unwrap().insert("ses_common".into(), 90.0);
    let sessions = Arc::new(fake);
    let board = |p: &str| AnalystBoard {
        project: p.into(),
        board: "B".into(),
        checkout: "/tmp/checkout".into(),
    };
    let base = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(PeakCompactClock),
        Some(compact_policy_1607()),
        7,
    );
    let u = AnalystUseCase {
        boards: vec![board("a"), board("b")],
        peak: PeakWindow {
            enabled: true,
            start_min: 360,
            end_min: 600,
        },
        ..base
    };
    u.tick().await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_common"],
        "в пике отложена только GLM-привязка, common адмитится"
    );
    assert_eq!(state.master_compact_ms("analyst", "a"), 0, "метки GLM нет");
    assert_eq!(
        state.master_compact_ms("analyst", "b"),
        20_000_000,
        "метка common стоит"
    );
}

#[tokio::test]
async fn low_complexity_moves_reviewer_out_of_peak_gate() {
    // #1689: smart (GLM) → common (синтетика фикстуры test) снимает peak-задержку,
    // хотя приоритет Medium и окно GLM активны (#1680).
    let mut row = task(7, Status::ReviewPlan);
    row.set_priority(Priority::Medium);
    row.set_complexity(uwuwu_domain::Complexity::Low);
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![row],
        Vec::new(),
        Arc::new(MemState::empty()),
        Arc::new(PeakClock),
        FakeSessions::new(),
        explicit_peak_models(),
    );

    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.deferred_peak, 0, "сдвинутый ревьювер не откладывается");
    assert_eq!(out.spawns_done, 1, "спавн состоялся в окне");
    let specs = sessions.specs.lock().unwrap();
    let work = specs
        .iter()
        .find(|s| !s.bootstrap)
        .expect("рабочая сессия в спеках");
    let common = uwuwu_domain::SpawnModel::parse(&common_raw()).expect("common-алиас");
    assert_eq!(work.model, common.model, "ревьювер на common (−1)");
}

#[tokio::test]
async fn low_complexity_wakeup_passes_peak() {
    // #1689: alive-wakeup ревьювера low (smart→common) не держится GLM-окном.
    // #2206: high-ревьюер на smart обход потерял — ждёт конца окна.
    for (number, priority, complexity) in [
        (41, Priority::Medium, uwuwu_domain::Complexity::Low),
        (42, Priority::High, uwuwu_domain::Complexity::Regular),
    ] {
        let mut row = plan_review_task(number, &format!("ses_rev_wake_{number}"));
        row.set_priority(priority);
        row.set_complexity(complexity);
        let state = Arc::new(MemState::empty());
        state
            .0
            .lock()
            .unwrap()
            .statuses
            .push((number, Status::ReviewPlan));
        state.mark_spawn("Задачи uwuwu", number, Slot::PlanReview, 500);
        state.set_last_seen_status("Задачи uwuwu", number, Status::ReviewPlan);
        let (u, _, sessions, _) = fixture_usecase_with_models(
            vec![row],
            vec![CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c1".into(),
                created_ms: 3000,
                database_id: None,
                body: "свежий коммент".into(),
            }],
            state,
            Arc::new(PeakClock),
            FakeSessions::new(),
            explicit_peak_models(),
        );

        let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

        if complexity == uwuwu_domain::Complexity::Low {
            assert_eq!(out.wakeups_deferred, 0, "{number}: будильник не отложен");
            assert_eq!(out.wakeups, 1, "{number}: будильник доставлен");
            assert!(!sessions.prompts.lock().unwrap().is_empty());
        } else {
            assert_eq!(
                out.wakeups_deferred, 1,
                "{number}: high-ревьюер ждёт конца окна"
            );
            assert_eq!(out.wakeups, 0);
            assert!(sessions.prompts.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn low_complexity_dead_respawn_passes_peak() {
    // #1689: dead-respawn ревьювера low уходит на common в окне GLM.
    // #2206: high-ревьюер на smart не респавнится до конца окна.
    for (number, priority, complexity) in [
        (43, Priority::Medium, uwuwu_domain::Complexity::Low),
        (44, Priority::High, uwuwu_domain::Complexity::Regular),
    ] {
        let session = format!("ses_rev_dead_{number}");
        let mut row = plan_review_task(number, &session);
        row.set_priority(priority);
        row.set_complexity(complexity);
        let state = Arc::new(MemState::empty());
        state
            .0
            .lock()
            .unwrap()
            .statuses
            .push((number, Status::ReviewPlan));
        let sessions = FakeSessions::new();
        sessions.dead_sessions.lock().unwrap().push(session.clone());
        let (u, _, sessions, _) = fixture_usecase_with_models(
            vec![row],
            Vec::new(),
            state,
            Arc::new(PeakClock),
            sessions,
            explicit_peak_models(),
        );

        let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

        if complexity == uwuwu_domain::Complexity::Low {
            assert_eq!(out.wakeups_deferred, 0, "{number}: респавн не отложен");
            assert!(
                !sessions.spawned.lock().unwrap().is_empty(),
                "{number}: респавн состоялся"
            );
        } else {
            assert_eq!(
                out.wakeups_deferred, 1,
                "{number}: high-ревьюер не респавнится в пике"
            );
            assert!(sessions.spawned.lock().unwrap().is_empty());
        }
    }
}

/// V1 — гиркин сценария владельца (18.11), уточнённый #2206: N medium
/// в работе и high-задачи. Пик: идущие medium GLM-ходы прерываются,
/// medium-спавны отложены, high идут. После окна: medium выезжают штатно.
#[tokio::test]
async fn owner_scenario_peak_holds_medium_spawns_high_then_releases_medium_after_window() {
    let state = Arc::new(MemState(Mutex::default()));
    let busy = row_with_session(300, "ses_dev_busy", Priority::Medium);
    let (u, board, sessions, _, clock) = matrix_usecase(
        vec![
            busy,
            medium_design(301),
            medium_design(302),
            high_design(303),
            high_design(304),
        ],
        Vec::new(),
        state,
        false,
    );
    live_busy(&sessions, "ses_dev_busy");
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 2, "medium-спавны отложены пиком");
    assert_eq!(out.spawns_done, 2, "high идут сквозь пик штатно");
    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_dev_busy"],
        "#2206: идущий medium GLM-ход прерван окном"
    );
    assert_eq!(out.peak_aborts, 1);
    assert!(
        !sessions
            .deleted
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "ses_dev_busy"),
        "сессия сохранена — после окна ход продолжится в ней же"
    );
    assert_eq!(out.stall_flagged, 0, "ложных эскалаций нет");

    // Пик кончился; high-строки двинулись стадией (агент перевёл сам,
    // ячейки живы), medium-кандидаты едут после окна.
    clock.in_peak.store(false, Ordering::SeqCst);
    *board.rows.lock().unwrap() = vec![
        row_with_session(300, "ses_dev_busy", Priority::Medium),
        row_with_session(303, "ses_dev_h303", Priority::High),
        row_with_session(304, "ses_dev_h304", Priority::High),
        medium_design(301),
        medium_design(302),
    ];
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.spawns_done, 2, "medium запущены штатно после окна");
    assert_eq!(out2.deferred_peak, 0);
    assert_eq!(out2.stall_flagged, 0);
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("session#301="))
            && log.iter().any(|l| l.starts_with("session#302=")),
        "обе medium-строки заспавнены: {log:?}"
    );
}

/// V2: ребут ноды убил ход high-сессии в пике. Респавн high проходит пик
/// немедленно, роль слота не меняется (#1300: рестарт не подменяет
/// stage-агента — спавн той же роли).
#[tokio::test]
async fn node_reboot_mid_high_turn_respawns_same_developer_role_in_peak() {
    let state = Arc::new(MemState(Mutex::default()));

    // тот же раунд (статус не менялся) — путь чистого respawn
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((310, Status::InProgress));
    let (u, _, sessions, _, _) = matrix_usecase(
        vec![row_with_session(310, "ses_dev_dead", Priority::High)],
        Vec::new(),
        state,
        false,
    );
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dev_dead".into());
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "high-респавн в пике немедленный");
    assert_eq!(out.wakeups_deferred, 0, "пик high-респавн не держит");
    let specs = sessions.specs.lock().unwrap();
    let work = specs.last().expect("рабочая сессия респавна");
    assert!(
        matches!(work.agent, uwuwu_domain::AgentSlot::Role(Agent::Developer)),
        "#1300: спавн той же роли слота (developer), получено {:?}",
        work.agent
    );
}

/// V3: окно кончилось, пока нода была выключена. Гейт оценивается временем
/// тика, не временем постановки — deferred исполняется на первом тике
/// после окна (UC-05: отложено «до конца окна», не навсегда).
#[tokio::test]
async fn deferred_medium_spawn_executes_on_first_tick_after_window() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _, clock) =
        matrix_usecase(vec![medium_design(320)], Vec::new(), state, false);
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 1);
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "в пике спавна нет"
    );
    clock.in_peak.store(false, Ordering::SeqCst);
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out2.spawns_done, 1,
        "отложенное исполняется на первом тике после окна"
    );
    assert_eq!(out2.deferred_peak, 0);
}

/// V4 (ревизия развилки — факт кода): deferred-носителя нет — откладка
/// пересчитывается гейтом от времени тика, `deferred_peak` — диагностический
/// счётчик Out, TickStateStore deferred не держит. Рестарт uwuwu-server
/// (пустой state) в пике ничего не теряет: после конца окна спавн
/// исполняется. Бюджет in-memory (ADR-107) не применим: очередь не
/// материализована вовсе.
#[tokio::test]
async fn server_restart_in_peak_loses_nothing_deferred_recomputed_from_clock() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _, clock) =
        matrix_usecase(vec![medium_design(330)], Vec::new(), state.clone(), false);
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 1, "в пике medium отложен");

    // рестарт: state-носитель пуст (JSON пережил бы, но deferred в нём
    // и не бывал), время идёт
    *state.0.lock().unwrap() = MemStateInner::default();
    clock.in_peak.store(false, Ordering::SeqCst);
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out2.spawns_done, 1,
        "отложенный спавн не потерян рестартом — носителя и не требовалось"
    );
    assert!(
        !sessions.spawned.lock().unwrap().is_empty(),
        "сессия создана после рестарта"
    );
}

/// V5, уточнённый #2206: high завершается в пике, но следующий спавн
/// high-цепочки — это ревьювер на GLM, поэтому он ждёт конца окна;
/// после 10:00 UTC выезжает в ту же стадию тем же агентом.
#[tokio::test]
async fn high_chain_next_stage_reviewer_waits_for_peak_end_2206() {
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(340, Status::ReviewPlan);
    t.set_priority(Priority::High);
    let (u, _, sessions, _, clock) = matrix_usecase(vec![t], Vec::new(), state, false);
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "ревьюер high не стартует до конца окна");
    assert_eq!(out.deferred_peak, 1);

    clock.in_peak.store(false, Ordering::SeqCst);
    let after = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(after.spawns_done, 1, "после окна ревьюер выезжает");
    let specs = sessions.specs.lock().unwrap();
    let work = specs.last().expect("сессия ревьювера");
    assert!(
        matches!(
            work.agent,
            uwuwu_domain::AgentSlot::Role(Agent::PlanReviewer)
        ),
        "стадия ревью-плана — агент plan-reviewer, получено {:?}",
        work.agent
    );
}

/// V7: накопленный deferred-backlog выезжает после окна батчами по капу,
/// без потерь, в порядке очереди (ADR-107: пауза — не отмена).
#[tokio::test]
async fn deferred_backlog_drains_after_window_in_rank_order_within_cup() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, board, _, _, clock) = matrix_usecase(
        vec![medium_design(360), medium_design(361), medium_design(362)],
        Vec::new(),
        state,
        false,
    );
    let out = u.run(&peak_plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.deferred_peak, 3, "весь backlog отложен окном");
    clock.in_peak.store(false, Ordering::SeqCst);
    let out2 = u.run(&peak_plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out2.spawns_done, 2, "первый батч — по капу");
    assert_eq!(out2.held_cup, 1, "хвост backlog ждёт следующий тик");

    // тик записал ячейки первой пары на носитель — строки в работе
    *board.rows.lock().unwrap() = vec![
        row_with_session(360, "ses_dev_h360", Priority::Medium),
        row_with_session(361, "ses_dev_h361", Priority::Medium),
        medium_design(362),
    ];
    let out3 = u.run(&peak_plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out3.spawns_done, 1, "хвост выехал — потерь нет");
    let log = board.log.lock().unwrap();
    for n in [360, 361, 362] {
        assert!(
            log.iter().any(|l| l.starts_with(&format!("session#{n}="))),
            "строка {n} исполнена (весь backlog довезён): {log:?}"
        );
    }
}

/// V8 (ревизия 2 — два вида deferred): только medium в пике.
/// (а) орфан без сессии: спавн-ветка → DeferredPeak, до сталл-пасса не
/// доходит; (б) живая idle-сессия (ход завершён до окна) с зависшим
/// будильником: шорт-кат WakeAct::Deferred минует stall_pass. Ни одна
/// строка не эскалируется (ADR-044/101: сталл — про живую сессию, не про
/// отложенный спавн; страховка idle-сессии в окне).
#[tokio::test]
async fn peak_defers_medium_without_false_stalls_orphans_and_pending_wakeups() {
    let state = Arc::new(MemState(Mutex::default()));
    let idle = row_with_session(371, "ses_dev_idle", Priority::Medium);
    let (u, board, sessions, _, _) = matrix_usecase(
        vec![medium_design(370), idle],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "свежий коммент — будильник pendинг до конца окна".into(),
        }],
        state,
        true, // idle_reply: ход завершён (финал) — до сталл-пинга далеко
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.deferred_peak, 1, "орфан-спавн отложен пиком");
    assert_eq!(
        out.wakeups_deferred, 1,
        "будильник живой сессии отложен пиком (шорт-кат мимо сталл-пасса)"
    );
    assert_eq!(out.stall_pings, 0, "deferred не пингается сталлом");
    assert_eq!(out.stall_flagged, 0, "deferred не эскалируется сталлом");
    assert_eq!(out.soft_pings, 0);
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "доставка будильника не ушла в пике"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("status#")),
        "статусы строк нетронуты (никаких Needs attention): {log:?}"
    );
}

/// Ревизия 2 (находка Low ревью плана): гейт деферрит весь не-high
/// (`priority != High`) — низкие ранги пинятся явно, дрейф рангов пойман.
#[tokio::test]
async fn low_and_empty_priorities_defer_in_peak_same_gate() {
    let state = Arc::new(MemState(Mutex::default()));
    let mut low = task(380, Status::Design);
    low.set_priority(Priority::Low);
    let empty = task(381, Status::Design); // дефолт Empty — ниже low
    let (u, board, sessions, _, _) = matrix_usecase(vec![low, empty], Vec::new(), state, false);
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.deferred_peak, 2,
        "low и empty отложены тем же гейтом пика"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert_eq!(out.stall_flagged, 0, "эскалаций нет");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#")),
        "статусы нетронуты"
    );
}

/// Тест-раунд #1310 (допокрытие тестировщика): отложенный пиком будильник
/// доставляется после окна — деферр не пишет seen-маркер, коммент не
/// теряется и не дублируется (UC-05 «откладывается до конца окна»,
/// семейство V4/V8 «не потерять отложенное»). Разрыв = молчаливая потеря
/// коммента после окна при записи маркера на деферре — счётчиками
/// (wakeups_deferred) этот класс не виден.
#[tokio::test]
async fn deferred_wakeup_delivered_after_window_without_loss_or_dup() {
    let state = Arc::new(MemState(Mutex::default()));
    let idle = row_with_session(390, "ses_dev_idle", Priority::Medium);
    let (u, _, sessions, _, clock) = matrix_usecase(
        vec![idle],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            created_ms: 3000,
            database_id: None,
            body: "свежий коммент владельца".into(),
        }],
        state.clone(),
        true, // idle_reply: ход завершён до окна — коммент свежее ответа
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups_deferred, 1, "в пике будильник отложен");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "доставки в окне нет"
    );
    assert!(
        sessions.switched_models.lock().unwrap().is_empty(),
        "#1923: в пике смена модели не шлётся — ход ещё не доставляется"
    );
    assert!(
        state.last_seen_id().is_none(),
        "seen-маркер на деферре не пишется — иначе коммент потеряется после окна"
    );

    // Окно кончилось: тот же коммент доставляется, маркер поглощает его
    clock.in_peak.store(false, Ordering::SeqCst);
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 1, "отложенный будильник доставлен после окна");
    assert!(
        sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.starts_with("ses_dev_idle|")),
        "#1923: после окна модель живой сессии приведена к карте до доставки"
    );
    {
        let prompts = sessions.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 1, "ровно одна доставка: {prompts:?}");
        assert!(
            prompts[0].starts_with("ses_dev_idle|Wakeup"),
            "промпт уходит в живую idle-сессию: {prompts:?}"
        );
    }
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("c1"),
        "коммент поглощён маркером — ретрая не будет"
    );

    // Следующий тик не дублирует доставку (маркер уже стоит)
    let out3 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out3.wakeups, 0, "повторной доставки нет");
    let wake_prompts = sessions
        .prompts
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.contains("Wakeup:"))
        .count();
    assert_eq!(wake_prompts, 1, "дублей wake-доставки нет");
}

/// (а) #1586: слот достаётся продолжению начатой — wakeup ReviewResult
/// на поздней доске — а не новому Design-кандидату high на первой доске.
#[tokio::test]
async fn continuation_wakeup_on_later_board_beats_new_design_on_first() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut newcomer, nf) = fresh_row(101, Status::Design);
    let (mut cont, cf) = staged_row(201, Status::ReviewResult, Slot::ResultReview, "ses_201");
    newcomer.set_priority(Priority::High);
    cont.set_priority(Priority::Medium);

    // тик уже видел строку в этом статусе — не переход (иначе fresh-eyes
    // снял бы ревью-ячейку безусловно и строка пошла путём Spawn)
    state.set_last_seen_status("B2", 201, Status::ReviewResult);
    let board = order_board(
        vec![newcomer],
        vec![cont],
        [(101u64, nf), (201u64, cf)].into_iter().collect(),
        [(
            201u64,
            vec![CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c201".into(),
                created_ms: 3000,
                database_id: None,
                body: "владелец: продолжай".into(),
            }],
        )]
        .into_iter()
        .collect(),
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(1000), // коммент 3000 свежее — fresh
        ..FakeSessions::new()
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_201", "", "succeeded", 0, false));
    let u = multi_board_usecase_with(board, sessions.clone(), state);
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.wakeups, 1, "wakeup продолжения доставлен");
    assert_eq!(out.spawns_done, 0, "новый кандидат слот не получил");
    assert_eq!(out.held_cup, 1, "новичок удержан капом");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts.iter().any(|p| p.starts_with("ses_201|Wakeup")),
        "доставка в ревью-сессию: {prompts:?}"
    );
}

/// (б) #1586: равный приоритет, порядок строк [новичок, продолжение] —
/// продолжение (InProgress с пустой дев-ячейкой → Action::Spawn) бьёт
/// Design medium того же приоритета.
#[tokio::test]
async fn continuation_in_progress_beats_same_priority_design_newcomer() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut newcomer, nf) = fresh_row(301, Status::Design);
    let (mut cont, cf) = fresh_row(302, Status::InProgress);
    newcomer.set_priority(Priority::Medium);
    cont.set_priority(Priority::Medium);
    let board = order_board(
        vec![newcomer, cont],
        vec![],
        [(301u64, nf), (302u64, cf)].into_iter().collect(),
        Default::default(),
    );
    let sessions = Arc::new(FakeSessions::new());
    let u = multi_board_usecase_with(board, sessions.clone(), state);
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "ровно один свободный слот");
    let specs = sessions.specs.lock().unwrap();
    let work = specs
        .iter()
        .find(|s| !s.bootstrap)
        .expect("рабочая сессия спавнится");
    assert!(
        work.title.contains("#302"),
        "продолжение 302 идёт раньше новичка 301, спавн: {}",
        work.title
    );
    assert_eq!(out.held_cup, 1, "новичок 301 удержан капом");
}

/// (д) #1586: пин порядка компонентов ключа — внутри тира новичков
/// приоритет раньше доски: high с поздней доски обгоняет medium первой.
#[tokio::test]
async fn within_tier_priority_beats_board_order() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut first_board, f1) = fresh_row(401, Status::Design);
    let (mut late_board, f2) = fresh_row(402, Status::Design);
    first_board.set_priority(Priority::Medium);
    late_board.set_priority(Priority::High);
    let board = order_board(
        vec![first_board],
        vec![late_board],
        [(401u64, f1), (402u64, f2)].into_iter().collect(),
        Default::default(),
    );
    let sessions = Arc::new(FakeSessions::new());
    let u = multi_board_usecase_with(board, sessions.clone(), state);
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "ровно один свободный слот");
    let specs = sessions.specs.lock().unwrap();
    let work = specs
        .iter()
        .find(|s| !s.bootstrap)
        .expect("рабочая сессия спавнится");
    assert!(
        work.title.contains("#402"),
        "high с поздней доски раньше medium с первой, спавн: {}",
        work.title
    );
    assert_eq!(out.held_cup, 1);
}

/// (г) #1586: возврат ReviewPlan → Design с мёртвой ячейкой — тир
/// продолжений на тике перехода: снапшот до round_transition несёт
/// ячейку, классификация по нему. Design medium с мёртвой ячейкой на
/// поздней доске бьёт нового Design high на первой доске.
#[tokio::test]
async fn design_return_with_dead_cell_is_continuation_on_transition_tick() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut newcomer, nf) = fresh_row(602, Status::Design);
    let (mut returned, rf) = staged_row(601, Status::Design, Slot::Design, "ses_601");
    newcomer.set_priority(Priority::High);
    returned.set_priority(Priority::Medium);

    // строка на тике перехода: prev-статус ревью плана, вердикт вернул
    // её в Design с мёртвой design-ячейкой
    state.set_last_seen_status("B2", 601, Status::ReviewPlan);
    let board = order_board(
        vec![newcomer],
        vec![returned],
        [(602u64, nf), (601u64, rf)].into_iter().collect(),
        Default::default(),
    );
    let sessions = Arc::new(FakeSessions {
        dead_sessions: Mutex::new(vec!["ses_601".into()]),
        ..FakeSessions::new()
    });
    let u = multi_board_usecase_with(board, sessions.clone(), state);
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "ровно один свободный слот");
    let specs = sessions.specs.lock().unwrap();
    let work = specs
        .iter()
        .find(|s| !s.bootstrap)
        .expect("рабочая сессия спавнится");
    assert!(
        work.title.contains("#601"),
        "возврат в Design с мёртвой ячейкой — продолжение: спавн {}",
        work.title
    );
    assert_eq!(out.held_cup, 1, "новичок 602 удержан капом");
}

/// (е) #1586: путь мягкого пинга в конкурирующей геометрии — маркер
/// живого случая #1521 именно `stall.soft_ping_held_cup`. Продолжение
/// с уснувшей сессией (16 мин, idle) на поздней доске против новичка
/// Design high на первой: свободный слот забирает пинг продолжения,
/// спавн новичка — следующий слот. На прежнем порядке (доска →
/// приоритет) тест красный: новичок первой доски спавнится раньше.
#[tokio::test]
async fn continuation_soft_ping_on_later_board_beats_new_design_on_first() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut newcomer, nf) = fresh_row(701, Status::Design);
    let (mut cont, cf) = staged_row(702, Status::InProgress, Slot::Dev, "ses_702");
    newcomer.set_priority(Priority::High);
    cont.set_priority(Priority::Medium);

    // строка уже видена тиком в этом статусе — не переход
    state.set_last_seen_status("B2", 702, Status::InProgress);
    let board = order_board(
        vec![newcomer],
        vec![cont],
        [(701u64, nf), (702u64, cf)].into_iter().collect(),
        Default::default(),
    );
    let sessions = Arc::new(FakeSessions {
        // тишина 16 мин от клока — мягкий порог (15 мин) пройден
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true, // ход завершён — класс мягкого пинга
        ..FakeSessions::new()
    });
    {
        let mut extra = sessions.extra.lock().unwrap();
        extra.push(fake_session("ses_702", "", "succeeded", 0, false));

        // кап полон: busy-филлер — не строка доски, пул жертв структурно
        // пуст — руки преемпшена у новичка нет (граница пина (в))
        extra.push(fake_session("ses_filler", "", "succeeded", 0, true));
    }
    let u = multi_board_usecase_with_clock(board, sessions.clone(), state, Arc::new(StallClock));

    // тик 1 — кап полон: пинг продолжения держится, новичок тоже
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out.soft_pings_deferred, 1,
        "пинг продолжения держится полным капом"
    );
    assert_eq!(out.spawns_done, 0, "новичок не спавнится при полном капе");
    assert_eq!(
        out.held_cup, 1,
        "новичок удержан: жертв нет (филлер — не строка)"
    );

    // слот освобождается (филлер погашен) — слот у пинга продолжения,
    // не у спавна новичка
    sessions.extra.lock().unwrap().retain(|s| !s.busy);
    let out2 = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out2.soft_pings, 1,
        "свободный слот — пинг продолжения доставлен"
    );
    assert_eq!(
        out2.spawns_done, 0,
        "спавн новичка не обогнал пинг продолжения"
    );
    assert_eq!(out2.held_cup, 1, "новичок ждёт следующего слота");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts
            .iter()
            .any(|p| p.starts_with("ses_702|") && p.contains("Soft ping")),
        "пинг доставлен в сессию продолжения: {prompts:?}"
    );
}

/// После выноса очереди в хелпер порядок кандидатов (#1586) остаётся
/// прежним: тир «продолжение» выше приоритета, внутри тира — приоритет,
/// затем порядок досок.
#[test]
fn candidate_queue_keeps_continuation_tier_and_priority_order() {
    fn plan(project: &str, board: &str) -> BoardPlan {
        BoardPlan {
            project: project.into(),
            board: board.into(),
            repo: "repo".into(),
            checkout: "checkout".into(),
            env_root: "env".into(),
            master_ci_applies: false,
        }
    }
    let b1 = plan("p1", "B1");
    let b2 = plan("p2", "B2");
    let mut newcomer_low = task(101, Status::Design);
    newcomer_low.set_priority(Priority::Low);
    let mut continuation_medium = task(102, Status::InProgress);
    continuation_medium.set_priority(Priority::Medium);
    let mut newcomer_high = task(201, Status::Design);
    newcomer_high.set_priority(Priority::High);
    let mut continuation_high = task(202, Status::InProgress);
    continuation_high.set_priority(Priority::High);
    let continuation_empty_b1 = task(103, Status::InProgress);
    let continuation_empty_b2 = task(203, Status::InProgress);
    let mut boards = vec![
        (
            &b1,
            vec![newcomer_low, continuation_medium, continuation_empty_b1],
        ),
        (
            &b2,
            vec![newcomer_high, continuation_high, continuation_empty_b2],
        ),
    ];

    let rows = crate::pipeline::tick::collect_candidates(&mut boards, None);

    assert_eq!(
        rows.iter()
            .map(|(_, _, _, t)| t.number())
            .collect::<Vec<_>>(),
        vec![202, 102, 103, 203, 201, 101],
        "продолжения раньше новичков; внутри тира — приоритет, затем доска"
    );
}

/// Дебаг-гейт одной строки (UWUWU_ONLY_TASK) после выноса очереди
/// по-прежнему оставляет в обходе только выбранную строку.
#[test]
fn candidate_queue_only_filter_keeps_single_row() {
    let board = BoardPlan {
        project: "p".into(),
        board: "B".into(),
        repo: "repo".into(),
        checkout: "checkout".into(),
        env_root: "env".into(),
        master_ci_applies: false,
    };
    let mut boards = vec![(
        &board,
        vec![task(7, Status::Design), task(8, Status::Design)],
    )];

    let rows = crate::pipeline::tick::collect_candidates(&mut boards, Some(8));

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].3.number(), 8);
}

// ── #2206: пик прерывает идущие ходы целевого провайдера ──

/// Часы для сталл-сцен пика: окно 06:40 UTC, монотонный now_ms достаточно
/// большой, чтобы порог мягкого пинга (16 мин) был пройден.
struct PeakBigClock;
impl Clock for PeakBigClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 400,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        100_000_000
    }
}

/// Идущий ход GLM в пике прерывается; сессия и ячейка остаются — после
/// окна стадия продолжается в том же контексте, без нового спавна.
#[tokio::test]
async fn glm_busy_turn_aborted_in_peak_2206() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, board, sessions, _, _) = matrix_usecase(
        vec![row_with_session(2206, "ses_glm_busy", Priority::Medium)],
        Vec::new(),
        state,
        false,
    );
    live_busy(&sessions, "ses_glm_busy");
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_glm_busy"],
        "ход GLM прерван в окне"
    );
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "сессия не удаляется: контекст раунда жив"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("clear#")),
        "ячейка сессии не снимается"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "новый ход в окне не начинается"
    );
}

/// Вне-peak провайдер фикстуры (test) не подпадает под пик: его идущий ход не прерывается.
#[tokio::test]
async fn off_peak_provider_busy_turn_kept_in_peak_2206() {
    let model = crate::spawn_models::models_fixture().for_agent(uwuwu_domain::Agent::Developer);
    assert!(
        !crate::spawn_models::peak_applies(&model, "zai-coding-plan"),
        "пин раскладки: developer на вне-peak провайдере фикстуры"
    );
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![row_with_session(2207, "ses_offpeak_busy", Priority::Medium)],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakClock),
        FakeSessions::new(),
        Arc::new(crate::spawn_models::models_fixture()),
    );
    live_busy(&sessions, "ses_offpeak_busy");
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.aborted.lock().unwrap().is_empty(),
        "ход вне-peak провайдера в пике не гасится"
    );
}

/// High-обход сохраняется и для гашения: high GLM-ход продолжается.
#[tokio::test]
async fn high_glm_busy_turn_kept_in_peak_2206() {
    let (u, _, sessions, _, _) = matrix_usecase(
        vec![row_with_session(2208, "ses_glm_high", Priority::High)],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        false,
    );
    live_busy(&sessions, "ses_glm_high");
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.aborted.lock().unwrap().is_empty(),
        "high обходит пик — его ход не прерывается"
    );
}

/// Восьмая точка гейта: мягкий пинг сталла тоже запускает ход, поэтому
/// молчащая GLM-сессия в пике не получает промпт до конца окна.
#[tokio::test]
async fn stall_soft_ping_held_in_peak_for_glm_2206() {
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![row_with_session(2209, "ses_glm_idle", Priority::Medium)],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakBigClock),
        FakeSessions {
            activity_ms: Some(100_000_000 - 16 * 60_000),
            idle_reply: true,
            // недостоверная проба живности уводит wakeup от раннего
            // пик-гейта — доstall-проход доходит до мягкого пинга (#1281)
            liveness_unknown: true,
            ..FakeSessions::new()
        },
        glm_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 0, "мягкий пинг GLM в пике не уходит");
    assert_eq!(out.soft_pings_deferred, 1, "пинг отложен до конца окна");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промпт в GLM-сессию не доставлен"
    );
}

/// Та же тишина у вне-peak провайдера фикстуры будится в пике — защита от перегиба гейта.
#[tokio::test]
async fn stall_soft_ping_passes_peak_for_off_provider_2206() {
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![row_with_session(2210, "ses_offpeak_idle", Priority::Medium)],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakBigClock),
        FakeSessions {
            activity_ms: Some(100_000_000 - 16 * 60_000),
            idle_reply: true,
            liveness_unknown: true,
            ..FakeSessions::new()
        },
        Arc::new(crate::spawn_models::models_fixture()),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.soft_pings, 1, "вне-peak провайдер будится в пике");
    assert!(sessions
        .prompts
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.contains("Soft ping")));
}

/// Часы с переключаемой фазой окна: тот же now_ms, другая оценка пика.
struct TogglePeakClock {
    in_peak: AtomicBool,
}
impl Clock for TogglePeakClock {
    fn utc_minute(&self) -> UtcMinute {
        if self.in_peak.load(Ordering::SeqCst) {
            UtcMinute {
                minute_of_day: 400,
                weekday: 3,
            }
        } else {
            UtcMinute {
                minute_of_day: 700,
                weekday: 3,
            }
        }
    }
    fn now_ms(&self) -> u64 {
        100_000_000
    }
}

/// Вопрос владельца: погашенная сессия поднимается сама после окна?
/// Да — гейты пересчитываются из часов тика, ячейка цела, новая сессия
/// не создаётся: тик после 10:00 UTC доставляет мягкий пинг в ту же сессию.
#[tokio::test]
async fn aborted_glm_turn_resumes_in_same_session_after_peak_2206() {
    let clock = Arc::new(TogglePeakClock {
        in_peak: AtomicBool::new(true),
    });
    let sessions = FakeSessions {
        activity_ms: Some(100_000_000 - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    sessions.live.lock().unwrap().push(LiveSighting {
        id: "ses_glm_resume".into(),
        agent: String::new(),
        directory: String::new(),
        outcome: String::new(),
        updated_ms: 0,
        total_tokens: 0,
    });
    sessions
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_glm_resume".into());
    let (u, board, sessions, _) = fixture_usecase_with_models(
        vec![row_with_session(2211, "ses_glm_resume", Priority::Medium)],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        clock.clone(),
        sessions,
        glm_models(),
    );

    let in_peak = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(in_peak.peak_aborts, 1, "ход прерван в окне");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "в окне промпта нет"
    );

    // исполнитель подтвердил останов хода: busy снят, сессия жива
    sessions.busy_ids.lock().unwrap().clear();
    clock.in_peak.store(false, Ordering::SeqCst);
    let after = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(after.soft_pings, 1, "после окна сессия поднимается сама");
    assert!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("Soft ping")),
        "пинг ушёл в ту же сессию"
    );
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новая сессия не создана — продолжение в старом контексте"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("clear#")),
        "ячейка не снималась"
    );
}

/// #2742: пик-abort жертвы с фолбэком не оставляет сессию прерванной
/// до конца окна — ход продолжается на резервной модели в том же
/// контексте (switch + continuation-промпт), без ручного вмешательства.
#[tokio::test]
async fn peak_abort_with_fallback_switches_and_continues_2742() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, board, sessions, _) = fixture_usecase_with_models(
        vec![row_with_session(2742, "ses_glm_fb", Priority::Medium)],
        Vec::new(),
        state,
        Arc::new(PeakClock),
        FakeSessions::new(),
        peak_live_fallback_models(),
    );
    live_busy(&sessions, "ses_glm_fb");
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.peak_aborts, 1, "ход прерван в начале окна");
    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_glm_fb"],
        "abort выполнен"
    );
    {
        // Guards — только внутри скоупа: binding до конца функции
        // deadlock'нул бы fake-шлюз на switch_model второго тика.
        let switched = sessions.switched_models.lock().unwrap();
        assert!(
            switched
                .iter()
                .any(|entry| entry.contains("ses_glm_fb|test/common-model#high")),
            "сессия переключена на фолбэк-модель: {switched:?}"
        );
        let prompts = sessions.prompts.lock().unwrap();
        assert!(
            prompts.iter().any(|p| p.contains("резервную")),
            "continuation-промпт ушёл в ту же сессию: prompts={prompts:?} wake_events={:?} switched={:?}",
            sessions.wake_events.lock().unwrap(),
            sessions.switched_models.lock().unwrap()
        );
    }
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "сессия не удалена"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("clear#")),
        "ячейка не снималась"
    );

    // #2745: второй тик в том же окне — сессия уже на фолбэке и
    // продолжена: повторного abort/switch/prompt быть не должно
    // (иначе abort → switch → prompt лупится каждый тик).
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.peak_aborts, 0, "второй тик: сессия не жертва");
    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_glm_fb"],
        "abort ровно один за окно"
    );
    let prompts2 = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts2.iter().filter(|p| p.contains("резервную")).count(),
        1,
        "continuation-промпт ровно один за окно: {prompts2:?}"
    );
}

/// Low/empty-жертва CUP, погашенная пиком, не добивается тем же тиком
/// преемпшеном: abort ровно один, delete и clear_session не вызываются.
#[tokio::test]
async fn peak_aborted_low_victim_not_preempted_again_2206() {
    let busy = Arc::new(FakeSessions::new());
    live_busy(&busy, "ses_v");
    live_busy(&busy, "ses_keep");
    let (u, board, sessions, _) = fixture_usecase_with_models(
        vec![
            row_with_session(1, "ses_v", Priority::Low),
            row_with_session(2, "ses_keep", Priority::High),
            high_design(3),
        ],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakClock),
        FakeSessions {
            live: busy.live.lock().unwrap().clone().into(),
            busy_ids: busy.busy_ids.lock().unwrap().clone().into(),
            ..FakeSessions::new()
        },
        glm_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 1)).await.unwrap();

    assert_eq!(out.peak_aborts, 1);
    assert_eq!(out.preempts, 0, "жертва снята из пула преемпшена");
    assert_eq!(sessions.aborted.lock().unwrap().as_slice(), ["ses_v"]);
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "delete не зовётся"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("clear#")),
        "ячейка цела"
    );
}

// ── #2206, уточнение владельца: ревьюер-стадии не имеют high-обходa пика ──

/// High-ревьюер на GLM не спавнится в окне: право high-обходa снято
/// для стадий ревью, остальные high-этапы продолжают работать.
#[tokio::test]
async fn high_glm_reviewer_spawn_defers_in_peak_2206() {
    let mut t = task(2213, Status::ReviewPlan);
    t.set_priority(Priority::High);
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![t],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.deferred_peak, 1, "ревьюер high ждёт конца окна");
    assert_eq!(out.spawns_done, 0, "ревьюер в пике не создаётся");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

/// Идущий high-ход ревьюера на GLM гасится в окне наравне с не-high:
/// обход сохранён только для не-ревьюер-стадий.
#[tokio::test]
async fn high_glm_reviewer_busy_turn_aborted_in_peak_2206() {
    let mut t = plan_review_task(2214, "ses_glm_reviewer_high");
    t.set_priority(Priority::High);
    let (u, board, sessions, _) = fixture_usecase_with_models(
        vec![t],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    );
    live_busy(&sessions, "ses_glm_reviewer_high");
    u.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_glm_reviewer_high"],
        "ревьюер high гасится в пике"
    );
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "сессия жива — продолжение после окна"
    );
    assert!(!board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|line| line.starts_with("clear#")));
}

/// Срез G (#2271): одна busy-сессия ведёт две строки (общая сессия
/// стадии) — пик гасит её один раз: второй abort той же сессии и
/// двойное уменьшение active_now недопустимы. Эффект для капа пинится
/// следствием: при капе 2 (shared + чужая busy) после одинарного
/// вычета спавнится ровно один ожидающий High-кандидат; двойной вычет
/// пропустил бы обоих.
#[tokio::test]
async fn shared_session_aborted_once_in_peak_2271() {
    let other = row_with_session(3, "ses_other", Priority::High);
    let mut waiter4 = task(4, Status::InProgress);
    waiter4.set_priority(Priority::High);
    let mut waiter5 = task(5, Status::InProgress);
    waiter5.set_priority(Priority::High);
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![
            row_with_session(1, "ses_shared", Priority::Low),
            row_with_session(2, "ses_shared", Priority::Low),
            other,
            waiter4,
            waiter5,
        ],
        Vec::new(),
        Arc::new(MemState(Mutex::default())),
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    );
    live_busy(&sessions, "ses_shared");
    live_busy(&sessions, "ses_other");
    let out = u.run(&peak_plan(Mode::Live, 2)).await.unwrap();

    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_shared"],
        "общая сессия гасится ровно один раз"
    );
    assert_eq!(out.peak_aborts, 1, "счётчик пика — один на сессию");
    let prompts = sessions.prompts.lock().unwrap();
    let spawned4 = prompts.iter().filter(|p| p.contains("Task #4")).count();
    let spawned5 = prompts.iter().filter(|p| p.contains("Task #5")).count();
    assert_eq!(
        (spawned4, spawned5),
        (1, 0),
        "active_now уменьшен ровно на 1: спавн у одного ожидающего, второй держит кап: {prompts:?}"
    );
    assert!(
        !sessions
            .deleted
            .lock()
            .unwrap()
            .contains(&"ses_shared".to_string()),
        "пик жертву не удаляет: deleted={:?}",
        sessions.deleted.lock().unwrap()
    );
}

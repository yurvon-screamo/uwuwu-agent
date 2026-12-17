//! Ревьюер-волна: привязки и каденс.

use super::*;

#[tokio::test]
async fn reviewer_spawns_for_review_analys_wave() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    let specs = sessions.specs.lock().unwrap();
    assert!(matches!(
        specs[0].agent,
        AgentSlot::Role(Agent::AnalystReviewer)
    ));
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "модель ревьювера аналитики — карта сервера (#1154, #1634 срез 4)"
    );
    assert_eq!(
        specs[0].variant.as_deref(),
        Some(variant_of(&common_raw()).as_str())
    );
}

#[tokio::test]
async fn reviewer_wave_runs_despite_busy_reviewer_and_cooldown() {
    // Парность со снятием гарда (#2413): живой busy-ревьювер волну
    // больше не блокирует; кулдаун по строке ниже работает как раньше.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::with_live("analyst-reviewer"));
    sessions
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst-reviewer".into());
    let (u, _) = review_uc(
        vec![titled(1, "x", Status::ReviewAnalys)],
        state,
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "волна идёт поверх busy-ревьювера"
    );

    // кулдаун по строке
    let inner = MemStateInner {
        analys_review_ms: vec![("B".into(), 1, 2000)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(vec![titled(1, "x", Status::ReviewAnalys)], state, sessions);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "ретрай умершей сессии — не чаще 15 мин"
    );
}

#[tokio::test]
async fn reviewer_reuses_alive_master_session() {
    // #1634 срез 2: живая привязка — волна едет в ту же сессию, спавна нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1, "волна доставлена");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавна нет — reuse"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "ровно один промпт за вход");
    assert!(
        prompts[0].starts_with("ses_master|"),
        "промпт в ту же сессию"
    );
}

#[tokio::test]
async fn reviewer_defers_on_unknown_master_session() {
    // #1634 срез 2: Unknown — ход отложен, привязка и гварды не тронуты.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        liveness_unknown: true,
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "отложка — не спавн и не reuse");
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert!(sessions.prompts.lock().unwrap().is_empty());
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка цела");
    assert_eq!(bound.0, "ses_master", "привязка не портится");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается отложкой"
    );
}

#[tokio::test]
async fn reviewer_recreates_on_model_divergence() {
    // #1634 C1: модель рождения != карты — пересоздание.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.1, common_raw(), "модель перезаписана картой");
}

#[tokio::test]
async fn reviewer_recreates_on_checkout_divergence() {
    // #1634 C1: checkout привязки != checkout конфига — пересоздание.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        &smart_raw(),
        "/stale/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.2, "/tmp/checkout", "checkout перезаписан конфигом");
}

#[tokio::test]
async fn reviewer_compact_fires_on_idle_master() {
    // #1634 срез 3: idle + занятость — нативный compact мастер-сессии.
    // e2e-контур: мок часов/порогов вместо реальных 240 мин idle.
    use crate::compact::{compact_verdict, CompactFacts, CompactPolicy};
    let policy = CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let facts = CompactFacts {
        busy: false,
        idle_ms: Some(2),
        usage_pct: Some(50.0),
        last_compact_ms: 0,
        now_ms: 100,
    };
    assert!(compact_verdict(&facts, &policy).fire, "матрица стреляет");
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 50.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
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
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0, "волны нет — только компакт");
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "одна адмиссия компакта"
    );
    assert!(state.master_compact_ms("analyst-reviewer", "p") > 0);
}

#[tokio::test]
async fn reviewer_prompt_fail_in_reuse_charges_nothing() {
    // Common-2 ревью: промпт в живую сессию упал — гварды и кулдаун
    // не заряжаются, ретрай следующим тиком.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: true,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "доставка не удалась");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавна нет");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается промпт-фейлом"
    );
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "цикл-гвард не заряжается промпт-фейлом"
    );
    assert_eq!(
        state
            .master_binding("analyst-reviewer", "p")
            .expect("привязка цела")
            .0,
        "ses_master"
    );
}

#[tokio::test]
async fn reviewer_prompt_fail_in_recreate_keeps_binding_for_retry() {
    // Common-2 ревью: create удался, промпт упал — привязка уже
    // перезаписана (ретрай reuse), гварды не заряжены.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions {
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: true,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "доставка не удалась");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1, "спавн был");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается промпт-фейлом"
    );
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.0, "ses_1", "следующий тик reuse-ит свежую сессию");
}

#[tokio::test]
async fn reviewer_compact_skips_dead_binding() {
    // Common-2 ревью: Dead-привязка компактом не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_old".into());
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_old".into(), 90.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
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
    let policy = crate::compact::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "адмиссий нет"
    );
}

#[tokio::test]
async fn reviewer_compact_skips_unknown_binding() {
    // Common-2 ревью: Unknown-привязка компактом не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        liveness_unknown: true,
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 90.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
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
    let policy = crate::compact::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "адмиссий нет"
    );
}

#[tokio::test]
async fn reviewer_compact_held_when_cup_full() {
    // Common-2 ревью: полный CUP откладывает весь компакт-проход.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 90.0);
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_busy", "developer", "", 0, true));
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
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
    let policy = crate::compact::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 1,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "проход отложен капом"
    );
    assert_eq!(
        state.master_compact_ms("analyst-reviewer", "p"),
        0,
        "метка не ставится"
    );
}

#[tokio::test]
async fn reviewer_prunes_orphan_project_binding() {
    // Low-1 ревью: проект ушел из конфига — сирота сносится, чужая роль цела.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst-reviewer", "gone", "ses_gone", "m", "/c");
    state.set_master_binding("analyst-reviewer", "p", "ses_p", "m", "/c");
    state.set_master_binding("analyst", "gone", "ses_a", "m", "/c");
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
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
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        compact: None,
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        state.master_binding("analyst-reviewer", "gone").is_none(),
        "сирота снесена"
    );
    assert!(
        state.master_binding("analyst-reviewer", "p").is_some(),
        "живая цела"
    );
    assert!(
        state.master_binding("analyst", "gone").is_some(),
        "чужая роль не тронута"
    );
}

#[tokio::test]
async fn reviewer_failed_spawn_does_not_charge_loop_or_cooldown() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _) = review_uc(
        vec![titled(1, "x", Status::ReviewAnalys)],
        state.clone(),
        Arc::new(FailingCreate),
    );
    assert!(u.tick().await.is_err(), "гейтвей упал — тик с ошибкой");
    let inner = state.0.lock().unwrap();
    assert!(
        inner.analys_review_loops.is_empty(),
        "попытка ревью не сожжена"
    );
    assert!(inner.analys_review_ms.is_empty(), "кулдаун не заряжен");
}

#[tokio::test]
async fn reviewer_loop_escalates_repeated_spawns() {
    // R2-C2: ревьювер-спавны при неизменном статусе — SpawnLoop (порог >4,
    // канон слотовых спавнов); систематически умирающий ревьювер не ретраится вечно
    let inner = MemStateInner {
        analys_review_loops: vec![(1, Status::ReviewAnalys, 4)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, board) = review_uc(
        vec![titled(1, "застрявшая", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "пятый спавн запрещён — эскалация"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#1=NeedsAttention"),
        "{:?}",
        *log
    );
    assert!(log.iter().any(|l| l.starts_with("comment#1")));
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "счётчик после эскалации сброшен"
    );
    assert!(
        state.0.lock().unwrap().own.is_empty(),
        "фабричный пост эскалации мимо реестра серверных постов (#1204) — \
         сигнал будит адресата как foreign"
    );
}

#[tokio::test]
async fn reviewer_guard_resets_when_row_leaves_review_analys() {
    // R2-C1: легитимный перезаход (ревьювер вернул в Analys) — счётчик
    // ревью-спавнов с нуля, ложной эскалации дорабатываемых строк нет
    let inner = MemStateInner {
        analys_review_loops: vec![(5, Status::ReviewAnalys, 3)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(5, "на доработке", Status::Analys)],
        state.clone(),
        sessions,
    );
    u.tick().await.unwrap();
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "счётчик ревью-спавнов сброшен при выходе из Review Analys"
    );
}

#[tokio::test]
async fn reviewer_guard_survives_while_row_in_review_analys() {
    // живой умирающий ревьювер: строка НЕ покидала Review Analys —
    // счётчик копится (гвард R1-C2 работает)
    let inner = MemStateInner {
        analys_review_loops: vec![(7, Status::ReviewAnalys, 2)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(7, "ждёт ревью", Status::ReviewAnalys)],
        state.clone(),
        sessions,
    );
    u.tick().await.unwrap();
    assert_eq!(
        state.0.lock().unwrap().analys_review_loops.len(),
        1,
        "строка в Review Analys — счётчик не тронут"
    );
}

#[tokio::test]
async fn reviewer_env_session_does_not_hold_dev_spawn() {
    // ревьювер, досматривающий вердикт прошлого раунда (та же env-
    // директория), спавн дева не держит — семьи разные
    let sessions =
        FakeSessions::with_env_session("ses_rev", "/tmp/env/52", "code-quality-reviewer", "", 2000);
    let (u, _, _, _) = usecase_with_sessions(
        vec![task(52, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "чужая семья не держит дев-спавн");
    assert_eq!(out.held_live, 0);
}

// ===== Дельта ревью R2: пары гвардов не разъезжаются, сброс на выходе, prune обоих =====

#[tokio::test]
async fn reviewer_guard_pairs_survive_priority_sort() {
    // R2-H1: сортировка волны до построения гвардов — счётчик пишется
    // своей строке. Доска отдаёт [#2 (Empty, свежая), #1 (High, 1 повтор)]:
    // после сортировки волна [#1, #2], счётчики — по 2 и 1 соответственно.
    let inner = MemStateInner {
        analys_review_loops: vec![(1, Status::ReviewAnalys, 1)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let mut low = titled(2, "пустой приоритет", Status::ReviewAnalys);
    low.set_priority(uwuwu_domain::Priority::Empty);
    let mut high = titled(1, "высокий", Status::ReviewAnalys);
    high.set_priority(uwuwu_domain::Priority::High);

    // порядок строк доски: low первым, high вторым — сортировка переставит
    let (u, _) = review_uc(
        vec![low, high],
        state.clone(),
        Arc::new(FakeSessions::new()),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    let inner = state.0.lock().unwrap();
    let got = |n: u64| {
        inner
            .analys_review_loops
            .iter()
            .find(|(num, _, _)| *num == n)
            .map(|(_, _, r)| *r)
    };
    assert_eq!(got(1), Some(2), "своя пара: 1+1=2");
    assert_eq!(got(2), Some(1), "своя пара: 0+1=1");
}

#[tokio::test]
async fn analyst_review_runs_when_cup_full() {
    // #2112: ревью-волна идёт поверх капа — полный кап не откладывает ход.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let (u, _) = review_uc_with_cup(
        vec![titled(302, "проработанная заявка", Status::ReviewAnalys)],
        state,
        sessions.clone(),
        1,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(
        spawned, 1,
        "ревью-волна при полном капе всё равно спавнится"
    );
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn reviewer_multiboard_waves_run_over_cap() {
    // #2112: ревью-волна, как и волна аналитика, идёт поверх капа — при
    // busy == cap−1 вторая доска не ждёт слота. Разные проекты — разные
    // мастер-привязки, как требует конфиг (дубль имени проекта не принимается).
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let u = AnalystReviewUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![
                titled(400, "проработана 1", Status::ReviewAnalys),
                titled(401, "проработана 2", Status::ReviewAnalys),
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
        }),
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
        cup: 2,
        compact: None,
    };
    let delivered = u.tick().await.unwrap();
    assert_eq!(delivered, 2, "обе доски доставляют ревью-волны поверх капа");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 2, "спавн обеих досок в одном тике");
    assert_eq!(specs[0].directory, "/checkout-1");
    assert_eq!(specs[1].directory, "/checkout-2");
}

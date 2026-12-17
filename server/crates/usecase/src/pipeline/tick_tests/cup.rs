//! CUP/преемпшн: слоты, держи-паттерны, зрение исполнителя.

use super::*;

#[tokio::test]
async fn cup_holds_spawn_in_live() {
    // #1244: кап держат фактические запуски (busy + состоявшиеся спавны
    // тика), не очередь кандидатов — 8 кандидатов при cap 7: 7 спавнов
    // проходят, излишек ждёт следующего тика (старая формула считала
    // кандидатов активными и холдила всех: дедлок бэклога)
    let rows: Vec<Task> = (1..=8).map(|n| task(n, Status::InProgress)).collect();
    let (u, board, _sessions, _) = usecase(rows, PrState::Missing);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 7, "бэклог заполняет кап до края");
    assert_eq!(out.held_cup, 1, "излишек кандидатов ждёт следующего тика");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#")),
        "статусы не трогаем (сессии пишем — это спавны)"
    );
}

#[tokio::test]
async fn dead_stage_session_does_not_hold_cup() {
    // #1200: кап держат живые LLM-работы, не статусы — строка с мёртвой
    // сессией не активна, и её слот достаётся следующему запуску
    let mut dead = task(40, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_40").unwrap(),
    );
    dead.apply_fields(f);
    let candidate = task(41, Status::InProgress);

    // тот же раунд (prev=In Progress) — dead40 идёт респавн-путём,
    // не кик-разморозкой
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((40, Status::InProgress));
    let (u, _, sessions, _) = usecase_with_state(vec![dead, candidate], PrState::Missing, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_40".into());

    // cup=2, busy=0: мёртвая сессия не держит кап, кандидат — очередь;
    // респавн и кандидат оба проходят (active_now 0→2), никто не ждёт
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(
        out.spawns_done, 2,
        "респавн мёртвой строки и кандидат — оба в слоте капа"
    );
    assert_eq!(out.held_cup, 0, "мёртвая сессия и очередь кап не держат");
}

#[tokio::test]
async fn dead_stage_and_candidate_hold_blind_when_list_unavailable() {
    // инверсия деградации (#1263): исполнитель проекта недоступен — спавны
    // не идут вовсе (hold без зрения), CUP-гейт не достигается; статусный
    // консервативный подсчёт остаётся для смешанного здоровья исполнителей
    let mut dead = task(42, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dead_42").unwrap(),
    );
    dead.apply_fields(f);
    let candidate = task(43, Status::InProgress);
    let sessions = FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        switched: Mutex::default(),
        prompts: Mutex::default(),
        spawned: Mutex::default(),
        activity_ms: Some(1000),
        compacted_activity_ms: std::sync::atomic::AtomicU64::new(0),
        dead_sessions: Mutex::default(),
        list_fails: true,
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
        activity_fails_sessions: Mutex::default(),
        liveness_unknown: false,
        unknown_sessions: Mutex::default(),
        usage_fails_sessions: Mutex::default(),
        compact_fails: false,
        compact_mark_probe: None,
        compact_mark_at_post: Mutex::default(),
        aborted: Mutex::default(),
        abort_fails: AtomicBool::new(false),
        switched_models: Mutex::default(),
        wake_events: Mutex::default(),
        switch_model_fails: AtomicBool::new(false),
        switch_model_unchanged: false,
        spawn_probe: AtomicBool::new(true),
        usage: Mutex::default(),

        compacted: Mutex::default(),
        compaction_ms: Mutex::default(),
        compaction_fails: AtomicBool::new(false),
        compaction_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        jobs_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_by_session: Mutex::default(),
        assistant_reply: Mutex::default(),
    };
    let (u, _, _, _) = usecase_with_sessions(
        vec![dead, candidate],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "слепой спавн невозможен — hold (#1263)");
    assert_eq!(out.held_blind, 1, "кандидат в слепом hold",);
    assert_eq!(
        out.wakeups, 0,
        "строка с probe-живой сессией прошла Observe: будки и доставки нет"
    );
    assert_eq!(out.held_cup, 0, "до CUP-гейта слепой hold не доходит");
}

#[tokio::test]
async fn mixed_health_cup_counts_only_reachable_busy() {
    // Отказной исполнитель не морозит живой (#1450): node-b (дефолт)
    // недоступен, доска p на живом node-a. Бывший strict-фолбэк считал бы
    // кап по статусам всех строк (2: мёртвая сессия + кандидат) — тот же
    // механизм сутки держал прод при капе 7 и 37 активных строках
    // (инцидент 21.11). Теперь кап = реальный busy живых списков (0):
    // мёртвая сессия строки 66 респавнится, кандидат 67 спавнится.
    // Строки самого отказного держит слепой hold (#1263), зрение проекта
    // чужой отказ не гасит.
    let rows = || {
        let mut session_row = task(66, Status::InProgress);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse("ses_dead_66").unwrap(),
        );
        session_row.apply_fields(f);
        vec![session_row, task(67, Status::InProgress)]
    };
    let build = || {
        let mut node_b = FakeSessions::new();
        node_b.list_fails = true;
        let node_a = FakeSessions::new();

        // list и GET согласованы: сессии нет в list → она мёртва и в
        // liveness (контракт second source #1163)
        node_a
            .dead_sessions
            .lock()
            .unwrap()
            .push("ses_dead_66".into());
        let mut by_project = std::collections::HashMap::new();
        by_project.insert(
            "p".to_string(),
            Arc::new(node_a) as Arc<dyn AgentSessionGateway>,
        );
        let router = SessionRouter::new(
            "node-b",
            Arc::new(node_b) as Arc<dyn AgentSessionGateway>,
            vec![("node-a".to_string(), by_project["p"].clone())],
            by_project,
        );

        // prev = текущий статус: мёртвая сессия строки 66 идёт
        // респавн-путём (не кик-разморозкой)
        let state = Arc::new(MemState(Mutex::default()));
        state
            .0
            .lock()
            .unwrap()
            .statuses
            .push((66, Status::InProgress));
        let board = Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(rows()),
            log: Mutex::default(),
            comments: Vec::default(),
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        });
        let prs = Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        });
        TickUseCase {
            board: board.clone(),
            sessions: Arc::new(router),
            prs: prs.clone(),
            clock: Arc::new(FixedClock),
            state,
            models: Arc::new(crate::spawn_models::models_fixture()),
            boot_ms: 0,
            peak_continued_sessions: Default::default(),
            quota: None,
            master_ci: None,
            writer: None,
            rate_limit_streaks: Default::default(),
            rate_limit_fallbacks: Default::default(),
        }
    };
    let out = build().run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.sessions_busy, 0,
        "кап = busy живых списков, не статусный счёт fallback'а"
    );
    assert_eq!(
        out.spawns_done, 2,
        "респавн мёртвой строки и кандидат проходят — деградация не паралич"
    );
    assert_eq!(out.held_cup, 0);
    assert_eq!(out.held_blind, 0, "чужой отказ не слепит зрение проекта");
}

#[tokio::test]
async fn foreign_executor_failure_does_not_blind_project_guard() {
    // пер-проектное зрение (#1263): упал ЧУЖОЙ исполнитель (дефолтный
    // node-b) — зрение проекта p (свой исполнитель node-a) живо: сестра в env
    // держит спавн как live-hold, а не как слепой; без сестры спавн идёт
    let sister = FakeSessions::with_env_session("ses_sis_65", "/tmp/env/65", "", "", 2000);
    let mut node_b = FakeSessions::new();
    node_b.list_fails = true;
    let mut by_project = std::collections::HashMap::new();
    by_project.insert(
        "p".to_string(),
        Arc::new(sister) as Arc<dyn AgentSessionGateway>,
    );
    let router = SessionRouter::new(
        "node-b",
        Arc::new(node_b) as Arc<dyn AgentSessionGateway>,
        vec![("node-a".to_string(), by_project["p"].clone())],
        by_project,
    );
    let state = Arc::new(MemState(Mutex::default()));
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task(65, Status::InProgress)]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });

    // master-break #1155×#1263 (см. соседний тест): probes не догнали
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
        head_sha: Mutex::default(),
        probe_fails: AtomicBool::new(false),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(router),
        prs: prs.clone(),
        clock: Arc::new(FixedClock),
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.held_live, 1,
        "зрение проекта живо при чужом отказе: сестра держит live-hold"
    );
    assert_eq!(out.held_blind, 0, "чужой отказ не слепит проект");
    assert_eq!(out.spawns_done, 0);
}

#[tokio::test]
async fn cup_counts_second_turn_sessions() {
    // Регресс #1231 (12 активных при cap=7): outcome — атрибут последнего
    // завершённого хода и при новом ходе не очищается. Сессия стадии на
    // 2+ ходе (busy, финал уже был) раньше выпадала из alive-фильтра
    // outcome.is_empty() и кап не держала — утренний штурм будильников
    // делал невидимыми почти все тратящие сессии.
    let mut working = task(150, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_2nd_150").unwrap(),
    );
    working.apply_fields(f);
    let candidate = task(151, Status::InProgress);
    let (u, _, sessions, _) = usecase(vec![working, candidate], PrState::Missing);
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_2nd_150".into(),
            parent_id: None,
            title: String::new(),
            agent: "developer".into(),
            updated_ms: 0,
            outcome: "succeeded".into(),
            total_tokens: 5000,
            directory: String::new(),
            busy: true,
        });
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out.spawns_done, 0,
        "busy-сессия 2+ хода держит кап — кандидат ждёт"
    );
    assert_eq!(out.held_cup, 1);
    assert_eq!(out.sessions_busy, 1, "наблюдаемость: busy в исходе тика");
}

#[tokio::test]
async fn cup_busy_counts_non_pipeline_sessions() {
    // Единый учёт (#1231): busy-сессия без строки доски (бот, крон-ран,
    // сайдкар, ручная сессия владельца) тратит тот же LLM-бюджет —
    // union-скан считает ВСЕ ходы исполнителя, не только stage-строки.
    let candidate = task(160, Status::InProgress);
    let (u, _, sessions, _) = usecase(vec![candidate], PrState::Missing);
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_bot".into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            updated_ms: 0,
            outcome: String::new(),
            total_tokens: 9000,
            directory: String::new(),
            busy: true,
        });
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out.spawns_done, 0,
        "непайплайн busy-сессия держит единый кап"
    );
    assert_eq!(out.held_cup, 1);
}

#[tokio::test]
async fn idle_sessions_do_not_hold_cup() {
    // Регресс 17.11 (#1206-семья): «живая» в API конвейерная сессия,
    // спящая между ходами (никогда не финализируется), считалась
    // LLM-тратящей — кап забивался спящими, все новые спавны холдились
    // всю ночь (active=18 при cap=7). Кап держат только busy-строки
    // (ход идёт) и состоявшиеся спавны тика (#1244); idle-сессии
    // не тратят LLM и кап не держат.
    let mut rows = Vec::new();
    for n in 70..80u64 {
        let mut t = task(n, Status::InProgress);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse(&format!("ses_sleep_{n}")).unwrap(),
        );
        t.apply_fields(f);
        rows.push(t);
    }
    rows.push(task(99, Status::InProgress)); // кандидат на спавн
    let state = Arc::new(MemState(Mutex::default()));
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });

    // все спящие сессии — живые в API (spawned), но idle (ход завершён)
    let sessions = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        idle_reply: true,
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        ..Default::default()
    });
    sessions
        .spawned
        .lock()
        .unwrap()
        .extend((70..80u64).map(|n| format!("ses_sleep_{n}")));
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
        head_sha: Mutex::default(),
        probe_fails: AtomicBool::new(false),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: prs.clone(),
        clock: Arc::new(FixedClock),
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.spawns_done, 1,
        "кандидат спавнится: спящие idle-сессии кап не держат"
    );
    assert_eq!(
        out.held_cup, 0,
        "active = busy, очередь кандидатов кап не держит (#1244)"
    );
}

#[tokio::test]
async fn strict_scan_down_plain_spawn_held() {
    // инверсия деградации (#1263): скан исполнителя недоступен — спавн
    // без зрения невозможен (слепой спавн поверх живой сестры = инцидент
    // #1241); hold до восстановления списка, луп-гвард не заряжается
    let mut sessions = FakeSessions::new();
    sessions.list_fails = true;
    let (u, _, _, _) = usecase_with_sessions(
        vec![task(61, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 0, "слепой спавн невозможен — hold (#1263)");
    assert_eq!(out.held_blind, 1);
    assert_eq!(out.held_live, 0);
}

#[tokio::test]
async fn blind_scan_plain_spawn_over_live_sister_holds() {
    // #1263 (красный на pre-fix): список недоступен, в env строки живёт
    // дев-сестра — плейн-спавн поверх неё идёт вслепую. Инвариант тот же:
    // hold без спавна.
    let mut sessions = FakeSessions::with_env_session("ses_sister_64", "/tmp/env/64", "", "", 2000);
    sessions.list_fails = true;
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![task(64, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "плейн-спавн поверх живой сестры при слепом скане невозможен (#1263)"
    );
    assert_eq!(out.held_blind, 1);
}

#[tokio::test]
async fn cup_preempt_yields_slot_on_priority_drop() {
    // Канонический BDD: кап из busy low-активов, high в очереди → тик
    // гасит жертву (abort+delete), слот уходит high-кандидату
    let v1 = row_with_session(1, "ses_v1", Priority::Low);
    let v2 = row_with_session(2, "ses_v2", Priority::Low);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, board, sessions, _) = usecase(vec![v1, v2, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    live_busy(&sessions, "ses_v2");
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.preempts, 1, "одна жертва на отдачу слота");
    assert_eq!(out.spawns_done, 1, "high-кандидат получил слот");
    assert_eq!(out.held_cup, 0);
    let deleted = sessions.deleted.lock().unwrap();
    let victims: Vec<_> = deleted
        .iter()
        .filter(|d| d.starts_with("ses_v"))
        .cloned()
        .collect();
    assert_eq!(victims, ["ses_v1"], "гасится ровно одна low-жертва");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#")),
        "жертве статус не трогается (возобновление — plain-спавном)"
    );
}

#[tokio::test]
async fn cup_no_preempt_of_medium_active() {
    // Гард: high/medium-активы не гасятся никогда — high-кандидат ждёт
    let v = row_with_session(1, "ses_v1", Priority::Medium);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![v, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 0);
    assert_eq!(out.held_cup, 1, "medium-актив держит слот");
    assert_eq!(out.spawns_done, 0);
    assert!(sessions.deleted.lock().unwrap().is_empty());
    assert!(sessions.aborted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cup_preempt_never_kills_direct_row() {
    // #1616 (срез 5): direct-строка — не жертва преемпшена. Гашение —
    // фабричный «мув» по direct-строке (abort+delete сессии + снятие
    // клейма), потенциально чужой — владельческой; контракт #1357
    // безусловен («никаких мувов/проверок»). Direct-жертва даже более
    // «выгодна» пику до фикса (Empty предпочитается Low) — гасится
    // только ordinary
    let mut direct = row_with_session(1, "ses_direct_owner", Priority::Empty);
    direct.set_direct(true);
    let ordinary = row_with_session(2, "ses_v2", Priority::Low);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![direct, ordinary, waiter], PrState::Missing);
    live_busy(&sessions, "ses_direct_owner");
    live_busy(&sessions, "ses_v2");
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.preempts, 1, "жертва ровно одна — ordinary empty");
    let deleted = sessions.deleted.lock().unwrap();
    assert!(
        !deleted.iter().any(|d| d == "ses_direct_owner"),
        "сессия direct-строки не гасится: {deleted:?}"
    );
    assert_eq!(
        deleted
            .iter()
            .filter(|d| d.starts_with("ses_v"))
            .cloned()
            .collect::<Vec<_>>(),
        ["ses_v2"],
        "гасится ровно ordinary-жертва, несмотря на ранг"
    );
}

#[tokio::test]
async fn cup_preempt_skipped_when_budget_exhausted() {
    // Контракт порядка (круг 1): бюджетная проба ДО гашения — жертва
    // зря не гибнет, кандидат остаётся held до свободного бюджета
    let v = row_with_session(1, "ses_v1", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![v, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    sessions.spawn_probe.store(false, Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 0, "без готовности кандидата гашения нет");
    assert_eq!(out.held_cup, 1);
    assert!(sessions.deleted.lock().unwrap().is_empty());
    assert!(sessions.aborted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cup_preempt_abort_failure_holds_spawn() {
    // abort/delete не прошли — кандидат остаётся held, ретрай следующим
    // тиком; жертва не удалена (abort-first порядок)
    let v = row_with_session(1, "ses_v1", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![v, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    sessions.abort_fails.store(true, Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 0);
    assert_eq!(out.held_cup, 1);
    assert_eq!(out.actions_failed, 1, "отказ гашения — громкий");
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "abort не прошёл — delete не вызывается"
    );
}

#[tokio::test]
async fn cup_preempt_picks_freshest_lowest() {
    // Детерминизм: среди low-жертв — минимальный ранг, при равенстве
    // свежее заспавненная (контекст младше — дешевле потерять)
    let v1 = row_with_session(1, "ses_v1", Priority::Low);
    let v2 = row_with_session(2, "ses_v2", Priority::Low);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().spawn_ms = vec![(1, Slot::Dev, 5000), (2, Slot::Dev, 1000)];
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![v1, v2, waiter],
        PrState::Missing,
        FakeSessions::new(),
        state,
    );
    live_busy(&sessions, "ses_v1");
    live_busy(&sessions, "ses_v2");
    let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
    assert_eq!(out.preempts, 1);
    let deleted = sessions.deleted.lock().unwrap();
    let victims: Vec<_> = deleted
        .iter()
        .filter(|d| d.starts_with("ses_v"))
        .cloned()
        .collect();
    assert_eq!(
        victims,
        ["ses_v1"],
        "свежее заспавненная жертва гасится первой"
    );
}

fn nonrow_session(id: &str, title: &str, agent: &str) -> crate::ports::SessionInfo {
    crate::ports::SessionInfo {
        id: id.into(),
        parent_id: None,
        title: title.into(),
        agent: agent.into(),
        directory: "/tmp/checkout".into(),
        updated_ms: 0,
        outcome: "succeeded".into(),
        total_tokens: 100,
        busy: true,
    }
}

/// Срез H (#2271, формулировка #2242): при полном капе и отсутствии
/// строчных жертв преемпшен гасит busy дример-сессию (опознание: агент
/// dreamer), ячейки не трогает. Две сцены по ревью — жертва конкретна.
#[tokio::test]
async fn cup_preempts_busy_dreamer_session_2271() {
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, board, sessions, _) = usecase(vec![waiter], PrState::Missing);
    sessions.extra.lock().unwrap().extend([
        nonrow_session("ses_dreamer", "🌙 дример #9", "dreamer"),
        nonrow_session("ses_bot", "bot runner", "general"),
        nonrow_session("ses_chat", "Чат владельца", "developer"),
    ]);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();

    assert_eq!(out.preempts, 1, "слот отдан гашением нестрочной жертвы");
    assert_eq!(
        sessions.deleted.lock().unwrap().as_slice(),
        ["ses_dreamer"],
        "жертва — дример-сессия, не бот и не ручной чат"
    );
    assert_eq!(
        sessions.aborted.lock().unwrap().as_slice(),
        ["ses_dreamer"],
        "abort предшествует delete той же сессии"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#")),
        "нестрочной жертве ячейку не снимают — её нет"
    );
}

/// Срез H: крон-сессия (тайтл «⏰ …») — жертва тем же путём.
#[tokio::test]
async fn cup_preempts_busy_cron_session_2271() {
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, board, sessions, _) = usecase(vec![waiter], PrState::Missing);
    sessions.extra.lock().unwrap().extend([
        nonrow_session("ses_cron", "⏰ крон · 10.12", ""),
        nonrow_session("ses_bot", "bot runner", "general"),
        nonrow_session("ses_chat", "Чат владельца", "developer"),
    ]);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();

    assert_eq!(out.preempts, 1, "слот отдан гашением нестрочной жертвы");
    assert_eq!(
        sessions.deleted.lock().unwrap().as_slice(),
        ["ses_cron"],
        "жертва — крон-сессия, не бот и не ручной чат"
    );
    assert_eq!(sessions.aborted.lock().unwrap().as_slice(), ["ses_cron"]);
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#")),
        "нестрочной жертве ячейку не снимают — её нет"
    );
}

/// Срез H граница пула: бот и ручная сессия владельца жертвами не
/// становятся никогда — при их-only занятости преемпшена нет.
#[tokio::test]
async fn cup_never_preempts_bot_or_manual_sessions_2271() {
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![waiter], PrState::Missing);
    sessions.extra.lock().unwrap().extend([
        nonrow_session("ses_bot", "bot runner", "general"),
        nonrow_session("ses_chat", "Чат владельца", "developer"),
    ]);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();

    assert_eq!(out.preempts, 0, "бот/ручной чат вне пула жертв");
    assert!(sessions.deleted.lock().unwrap().is_empty());
    assert!(sessions.aborted.lock().unwrap().is_empty());
}

/// Срез H, ревью раунда 1 (#2271): строчная сессия не попадает в
/// нестрочный пул по совпадению маркера (агент dreamer), даже когда
/// её строка жертвенные фильтры не проходит (приоритет High). Иначе
/// гашение ушло бы нестрочным путём — с удалением, но без снятия ячейки.
#[tokio::test]
async fn cup_row_session_matching_dreamer_pattern_is_never_nonrow_victim_2271() {
    let holder = row_with_session(1, "ses_row_dreamer", Priority::High);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, board, sessions, _) = usecase(vec![holder, waiter], PrState::Missing);
    sessions.extra.lock().unwrap().extend([nonrow_session(
        "ses_row_dreamer",
        "🌙 дример #1",
        "dreamer",
    )]);
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();

    assert_eq!(out.preempts, 0, "строчная сессия вне нестрочного пула");
    assert_eq!(out.spawns_done, 0, "кап по-прежнему занят строчной сессией");
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "строчная сессия не удалена: {:?}",
        sessions.deleted.lock().unwrap()
    );
    assert!(sessions.aborted.lock().unwrap().is_empty());
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("clear#1")),
        "ячейка строки 1 не тронута: {:?}",
        board.log.lock().unwrap()
    );
}

#[tokio::test]
async fn cup_preempted_victim_defers_while_cap_full() {
    // Пин resume-пути: погашенная жертва (dead-сессия) не респавнится,
    // пока кап полон — respawn Deferred, строка ждёт свободного слота
    // cap=1: тик 1 — кап держат v1+v2 (busy), high-кандидат получает
    // жертву, но слот по-прежнему занят (busy остался ≥ cap) → без спавна
    let v1 = row_with_session(1, "ses_v1", Priority::Low);
    let v2 = row_with_session(2, "ses_v2", Priority::Low);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![v1, v2, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    live_busy(&sessions, "ses_v2");
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 1, "жертва отдана кандидату");
    assert_eq!(out.spawns_done, 0, "слот всё ещё занят вторым busy-активом");

    // тик 2: v1 погашена (вне списка и 404 на пробе); кап держит v2 →
    // кандидат гасит v2 и занимает слот; v1 (dead) — Deferred: кап полон
    sessions.live.lock().unwrap().retain(|s| s.id != "ses_v1");
    sessions.dead_sessions.lock().unwrap().push("ses_v1".into());
    let out2 = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out2.preempts, 1, "вторая жертва — под спавн кандидата");
    assert_eq!(out2.spawns_done, 1, "кандидат занял отнятый слот");
    assert_eq!(
        out2.wakeups_deferred, 1,
        "жертва без слота ждёт — Deferred, не петля"
    );
}

#[tokio::test]
async fn cup_preempt_empty_victim_by_medium_waiter() {
    // Empty-приоритет ниже low в очереди — жертва для medium-кандидата
    let v = row_with_session(1, "ses_v1", Priority::Empty);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::Medium);
    let (u, _, sessions, _) = usecase(vec![v, waiter], PrState::Missing);
    live_busy(&sessions, "ses_v1");
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 1, "Empty-актив гасится medium-кандидатом");
    assert_eq!(out.spawns_done, 1);
    let victims: Vec<_> = sessions
        .deleted
        .lock()
        .unwrap()
        .iter()
        .filter(|d| d.starts_with("ses_v"))
        .cloned()
        .collect();
    assert_eq!(victims, ["ses_v1"]);
}

#[tokio::test]
async fn cup_preempt_wave_does_not_escalate_victim_loop() {
    // #1412, класс: волна medium-кандидатов × low-жертва — каждое
    // гашение сбрасывает луп-гвард и кулдаун слота жертвы, ячейка
    // снимается: строка возвращается в очередь plain-спавном. Пять
    // циклов «гашение → возврат жертвы → гашение» — ни одной эскалации.
    // До фикса пятый возврат жертвы эскалирует «Респавн-петля» (гашение
    // не отличалось от смерти, счётчик рос без прогресса статуса).
    let victim = row_with_session(1, "ses_a", Priority::Low);
    let mut rows = vec![victim];
    rows.push(row_with_session(7, "ses_x", Priority::Medium)); // busy-фон
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(rows),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions::new());
    let clock = Arc::new(AdvancingClock(std::sync::Mutex::new(2000)));
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock: clock.clone(),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    };
    live_busy(&sessions, "ses_a");
    live_busy(&sessions, "ses_x");

    // Кандидаты приходят волнами (как ночные волны конвейера 19.11):
    // тик волны — кап полон (фон + рабочая жертва), кандидат held гасит
    // жертву под свой спавн; тик затишья — ход кандидата доведён (сессия
    // ушла из busy), слот свободен, жертва возвращается. Часы движутся
    // на 20 мин/тик (кулдаун 15 мин не стопорит возвраты).
    fn advance_tick(clock: &AdvancingClock) {
        *clock.0.lock().unwrap() += 20 * 60_000;
    }
    let mut preempts_total = 0;
    for wave in 0..5 {
        // волна: новый кандидат при полном капе — гашение жертвы
        board.rows.lock().unwrap().push({
            let mut t = task(2 + wave, Status::InProgress);
            t.set_priority(Priority::Medium);
            t
        });
        let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
        assert_eq!(
            out.preempts,
            1,
            "волна {}: жертва гасится кандидатом",
            wave + 1
        );
        preempts_total += out.preempts;
        let victim_session = victim_cell(&board).expect("ячейка жертвы от спавна");

        // доска: кандидат получил свою ячейку (последний спавн исполнителя)
        let cand_session = sessions
            .spawned
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("спавн кандидата в тике волны");
        set_row_cell(&board, 2 + wave, Slot::Dev, Some(&cand_session));
        busy_exactly(&sessions, &["ses_x".to_string()]); // ход кандидата доведён
        mark_dead(&sessions, &victim_session);
        sessions
            .live
            .lock()
            .unwrap()
            .retain(|s| s.id != victim_session && s.id != "ses_a");

        // доска: гашение сняло ячейку жертвы (set_victim_cell(None))
        set_victim_cell(&board, None);
        advance_tick(&clock);

        // затишье: слот свободен — жертва возвращается в работу
        let out = u.run(&plan(Mode::Live, 2)).await.unwrap();
        assert_eq!(
            out.spawns_done,
            1,
            "волна {}: жертва возвращается штатным спавном",
            wave + 1
        );

        // доска: спавн вернул ячейку жертвы (последний спавн исполнителя)
        let returned = sessions
            .spawned
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("спавн жертвы в тике затишья");
        set_victim_cell(&board, Some(&returned));
        assert_eq!(
            victim_cell(&board).as_deref(),
            Some(returned.as_str()),
            "волна {}: ячейка жертвы указывает на свежую сессию",
            wave + 1
        );
        busy_exactly(&sessions, &["ses_x".to_string(), returned]);
        advance_tick(&clock);
    }
    assert_eq!(preempts_total, 5, "пять гашений жертвы волной кандидатов");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#")),
        "ни одной эскалации за пять циклов гашений: ни жертве, ни кандидатам"
    );
    assert_eq!(
        log.iter().filter(|l| l.starts_with("clear#1=Dev")).count(),
        5,
        "каждое из пяти гашений сняло ячейку жертвы"
    );
}

#[tokio::test]
async fn cup_preempt_resets_victim_loop_guard_and_cooldown() {
    // Контракт сброса на месте гашения: луп-гвард слота жертвы и
    // кулдаун спавна чистятся, ячейка снимается (clear_session) —
    // строка возвращается в очередь с нулевым счётчиком.
    let victim = row_with_session(1, "ses_a", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::Medium);
    let state = Arc::new(MemState(Mutex::default()));
    {
        let mut g = state.0.lock().unwrap();

        // «прошлая жизнь» жертвы: счётчик петли и кулдаун от старых спавнов
        g.loops.push((1, Slot::Dev, Status::InProgress, 3));
        g.spawn_ms = vec![(1, Slot::Dev, 1000)];
    }
    let (u, board, sessions, _) =
        usecase_with_state(vec![victim, waiter], PrState::Missing, state.clone());
    live_busy(&sessions, "ses_a");
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 1, "жертва погашена");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "clear#1=Dev"),
        "ячейка жертвы снята гашением (clear_session)"
    );
    let loops = state.0.lock().unwrap().loops.clone();
    assert!(
        !loops.iter().any(|(n, s, _, _)| *n == 1 && *s == Slot::Dev),
        "луп-гвард слота жертвы сброшен гашением"
    );
    let ms = state.0.lock().unwrap().spawn_ms.clone();
    assert!(
        !ms.iter().any(|(n, s, _)| *n == 1 && *s == Slot::Dev),
        "кулдаун спавна слота жертвы сброшен — возврат в очередь не ждёт 15 мин"
    );
}

#[tokio::test]
async fn cup_no_preempt_in_peak_for_low_waiter() {
    // Пин порядка гейтов: DeferredPeak раньше HeldCup — не-high
    // кандидат в пик-окно не запускает CUP-преемпшен (его спавн заморожен).
    // #2206: при этом busy GLM-ход гасится правилом пика, а не преемпшеном:
    // различение по счётчикам и по целости ячейки.
    let v = row_with_session(1, "ses_v1", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::Low);
    let (u, board, sessions, _) = peak_usecase(
        vec![v, waiter],
        Vec::default(),
        Arc::new(MemState(Mutex::default())),
    );
    live_busy(&sessions, "ses_v1");
    let out = u.run(&peak_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.deferred_peak, 1, "low-кандидат заморожен окном");
    assert_eq!(out.preempts, 0, "замороженный кандидат не гасит жертву CUP");
    assert_eq!(out.peak_aborts, 1, "пик прервал идущий GLM-ход");
    assert_eq!(sessions.aborted.lock().unwrap().as_slice(), ["ses_v1"]);
    assert!(sessions.deleted.lock().unwrap().is_empty());
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("clear#")),
        "ячейка жива: гашение — не смерть"
    );
}

#[tokio::test]
async fn cup_no_preempt_in_fallback_scan_unavailable() {
    // Пин склейки #1259×#1263: пул жертв наполняется только при валидном
    // union-скане — fallback (list_sessions недоступен) жертв не гасит.
    // Слепое гашение = класс инцидента #1241: без зрения исполнителя
    // преемпшен невозможен, кандидат держится статусным подсчётом.
    let v = row_with_session(1, "ses_v1", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::High);
    let mut sessions = FakeSessions::new();
    sessions.list_fails = true;
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![v, waiter],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.held_blind, 1, "кандидат в слепом hold");
    assert_eq!(out.preempts, 0, "fallback жертв не гасит");
    assert!(sessions.aborted.lock().unwrap().is_empty());
    assert!(sessions.deleted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cup_idle_low_row_not_preempted_when_cap_held_by_others() {
    // Пин склейки #1259×#1231: busy в пуле жертв — из union-скана
    // (SessionInfo.busy). Idle low-строка (сессия жива на исполнителе,
    // ход завершён) капа не держит и жертвой не становится — даже когда
    // кап полон от busy-чужих. Сломанный busy-фильтр гасил бы спящую
    // сессию зря (abort+delete) вместо ожидания свободного слота.
    let idle = row_with_session(1, "ses_idle_low", Priority::Low);
    let busy = row_with_session(2, "ses_m", Priority::Medium);
    let mut waiter = task(3, Status::InProgress);
    waiter.set_priority(Priority::High);
    let (u, _, sessions, _) = usecase(vec![idle, busy, waiter], PrState::Missing);
    live_busy(&sessions, "ses_m");

    // idle-сайтинг: сессия жива в скане (alive), busy не несёт —
    // между ходами, капа не держит (#1231)
    sessions.live.lock().unwrap().push(LiveSighting {
        id: "ses_idle_low".into(),
        agent: String::new(),
        directory: String::new(),
        outcome: "succeeded".into(),
        updated_ms: 0,
        total_tokens: 0,
    });
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 0, "idle low-строка — не жертва");
    assert_eq!(out.held_cup, 1, "кап полон от busy medium — кандидат ждёт");
    assert!(
        sessions.aborted.lock().unwrap().is_empty(),
        "спящая сессия не абортится"
    );
    assert!(
        sessions.deleted.lock().unwrap().is_empty(),
        "спящая сессия не удаляется"
    );
}

/// V6: кап полон и пик идёт — HeldCup (high) и DeferredPeak (medium)
/// сосуществуют (пик проверяется раньше капа); после окна первым выезжает
/// high из held (очередь rank, sort_by_key), medium ждёт следующий слот.
/// Фон — high-сессия: #2206 гасит только не-high GLM-ходы, поэтому только
/// она держит кап в окне и сохраняет исходную матрицу гейтов.
#[tokio::test]
async fn cup_full_and_peak_coexist_high_exits_held_first_after_window() {
    let state = Arc::new(MemState(Mutex::default()));
    let busy = row_with_session(350, "ses_dev_busy", Priority::High);
    let (u, board, sessions, _, clock) = matrix_usecase(
        vec![busy, high_design(351), medium_design(352)],
        Vec::new(),
        state,
        false,
    );
    live_busy(&sessions, "ses_dev_busy"); // active = 1 = cup
    let out = u.run(&peak_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.held_cup, 1, "high держит полный кап");
    assert_eq!(
        out.deferred_peak, 1,
        "medium держит пик — пик проверяется раньше капа"
    );
    assert_eq!(out.spawns_done, 0, "в окне спавнов нет");
    clock.in_peak.store(false, Ordering::SeqCst);
    sessions.busy_ids.lock().unwrap().clear(); // ход доработался, слот свободен
    let out2 = u.run(&peak_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out2.spawns_done, 1, "за тик ровно кап спавнов");
    assert_eq!(out2.held_cup, 1, "medium ждёт следующий свободный слот");
    {
        let log = board.log.lock().unwrap();
        assert!(
            log.iter().any(|l| l.starts_with("session#351=")),
            "первым из held выехал high: {log:?}"
        );
        assert!(
            !log.iter().any(|l| l.starts_with("session#352=")),
            "medium не перепрыгнул очередь капа"
        );
    }

    // тик записал ячейку high на носитель — строка двинулась стадией
    *board.rows.lock().unwrap() = vec![
        row_with_session(350, "ses_dev_busy", Priority::Medium),
        row_with_session(351, "ses_dev_h351", Priority::High),
        medium_design(352),
    ];
    let out3 = u.run(&peak_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out3.spawns_done, 1, "medium выехал на следующем тике");
    assert!(board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("session#352=")));
}

/// (в) #1586, граница преемпшена (пин): кап полон, low-жертва busy;
/// продолжение-будильник держится — руки преемпшена нет (Deferred без
/// гашения), новичок Design high проходит гашением жертвы тем же тиком.
/// Асимметрия задокументирована: пин зелёный до и после смены порядка.
#[tokio::test]
async fn preempt_serves_spawn_newcomer_while_wakeup_continuation_holds() {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut newcomer, nf) = fresh_row(501, Status::Design);
    let (mut victim, vf) = staged_row(503, Status::InProgress, Slot::Dev, "ses_503");
    let (mut cont, cf) = staged_row(502, Status::ReviewResult, Slot::ResultReview, "ses_502");
    newcomer.set_priority(Priority::High);
    victim.set_priority(Priority::Low);
    cont.set_priority(Priority::Medium);
    state.set_last_seen_status("B2", 502, Status::ReviewResult);
    let board = order_board(
        vec![newcomer, victim],
        vec![cont],
        [(501u64, nf), (503u64, vf), (502u64, cf)]
            .into_iter()
            .collect(),
        [(
            502u64,
            vec![CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c502".into(),
                created_ms: 3000,
                database_id: None,
                body: "владелец: продолжай".into(),
            }],
        )]
        .into_iter()
        .collect(),
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(1000),
        ..FakeSessions::new()
    });
    {
        let mut extra = sessions.extra.lock().unwrap();
        extra.push(fake_session("ses_502", "", "succeeded", 0, false));
        extra.push(fake_session("ses_503", "", "succeeded", 0, true)); // busy-жертва держит кап
    }
    let u = multi_board_usecase_with(board, sessions.clone(), state);
    let out = u.run(&order_plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 1, "жертва 503 погашена в пользу новичка 501");
    assert_eq!(
        out.spawns_done, 1,
        "новичок 501 прошёл гашением тем же тиком"
    );
    assert_eq!(out.wakeups, 0);
    assert_eq!(
        out.wakeups_deferred, 1,
        "продолжение-будильник 502 держится: руки преемпшена нет"
    );
    assert!(
        sessions
            .aborted
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "ses_503"),
        "жертва погашена abort'ом"
    );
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

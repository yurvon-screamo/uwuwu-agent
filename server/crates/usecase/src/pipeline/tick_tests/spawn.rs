//! Спавн-ветки: роутинг, промпты, модель по сложности.

use super::*;

/// Пин lifecycle-роутинга (#1248): Design-спавн routed-проекта — create
/// (bootstrap и рабочая) И начальный prompt уходят в один гейтвей —
/// исполнителя проекта; дефолтный prompt не получил вовсе.
#[tokio::test]
async fn spawn_design_routes_create_and_initial_prompt_to_project_executor() {
    let default_gw = Arc::new(FakeSessions::new());
    let named_gw = Arc::new(FakeSessions::new());
    let u = routed_usecase(
        vec![task(438, Status::Design)],
        Vec::new(),
        Arc::new(FixedClock),
        default_gw.clone(),
        named_gw.clone(),
    );
    let out = u.run(&routed_plan(Mode::Live)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "Design-строка заспавнена");

    // bootstrap + рабочая сессия — на исполнителе проекта
    assert_eq!(
        named_gw.specs.lock().unwrap().len(),
        2,
        "create_session на named-исполнителе (bootstrap + рабочая)"
    );
    assert!(
        default_gw.specs.lock().unwrap().is_empty(),
        "дефолт не создаёт сессии routed-проекта"
    );

    // начальный prompt рабочей сессии — на исполнителе проекта
    let named_prompts = named_gw.prompts.lock().unwrap();
    assert_eq!(
        named_prompts.len(),
        1,
        "начальный prompt на named-исполнителе, получено: {named_prompts:?}"
    );
    let (session, _) = named_prompts[0].split_once('|').expect("session|text");
    let named_ids = named_gw.spawned.lock().unwrap();
    assert!(
        named_ids.contains(&session.to_string()),
        "промптится сессия, созданная на том же исполнителе"
    );
    assert!(
        default_gw.prompts.lock().unwrap().is_empty(),
        "дефолтный гейтвей начальный prompt НЕ получил"
    );
}

#[tokio::test]
async fn live_spawns_and_claims_session() {
    let (u, board, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1);
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        2,
        "bootstrap + work"
    );
    assert!(
        !sessions.prompts.lock().unwrap().is_empty(),
        "спавн-промпт отправлен"
    );
    assert!(board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("session#1")));
}

#[tokio::test]
async fn spawn_work_session_starts_in_repo_worktree() {
    // Arrange
    let (u, _board, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(out.spawns_done, 1);
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 2, "bootstrap + work");
    assert_eq!(
        specs[0].directory, "/tmp/checkout",
        "bootstrap stays in the master checkout"
    );
    assert_eq!(
        specs[1].directory, "/tmp/env/1/repo",
        "work session starts in the task worktree"
    );
}

/// Пин агента слота в спавн-конверте (#1300): дев-сессия рождается с
/// явным `agent=developer` и моделью из developer-ключа карты моделей
/// (ключ "default" остаётся bootstrap-сессиям) — опора на ambient-дефолт
/// исполнителя подменяла агента дев-сессии (инцидент #1044).
#[tokio::test]
async fn dev_spawn_pins_the_developer_agent() {
    // Кастомная карта с разведёнными ключами default/developer — пин
    // перехода модели: рабочая дев-сессия берёт developer-ключ.
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task(1, Status::InProgress)]),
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
    let sessions = Arc::new(FakeSessions::new());
    let aliases = crate::model_aliases::ModelAliases::new(
        uwuwu_domain::SpawnModel::parse("p/default").unwrap(),
        uwuwu_domain::SpawnModel::parse("p/dev").unwrap(),
        uwuwu_domain::SpawnModel::parse(&smart_raw()).unwrap(),
    );
    let mut assignments = crate::spawn_models::test_assignments();
    assignments.insert(
        "default".to_string(),
        crate::model_aliases::ModelAlias::Flash,
    );
    assignments.insert(
        "developer".to_string(),
        crate::model_aliases::ModelAlias::Common,
    );
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        models: Arc::new(crate::spawn_models::SpawnModels::new(
            aliases,
            assignments,
            "zai-coding-plan".to_string(),
        )),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1);
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 2, "bootstrap + work");
    let boot = &specs[0];
    let work = &specs[1];
    assert!(
        matches!(boot.agent, AgentSlot::Default),
        "bootstrap-сессия остаётся без агент-пина"
    );
    assert_eq!(boot.model.id(), "default", "bootstrap — default-ключ карты");
    assert!(
        matches!(work.agent, AgentSlot::Role(Agent::Developer)),
        "дев-сессия рождается с явным developer, получено {:?}",
        work.agent
    );
    assert_eq!(work.model.provider(), "p");
    assert_eq!(
        work.model.id(),
        "dev",
        "модель дева — из developer-ключа карты (переход с default-ключа осознанный)"
    );
}

/// Тайтл спавн-сессии несёт эмодзи-маркер стадии между номером и тайтлом
/// (задача #1212); bootstrap наследует тем же значением.
#[tokio::test]
async fn spawn_title_carries_stage_marker() {
    // Dev-слот (In Progress): маркер 🔨, bootstrap и work — одинаково
    let (u, _, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    {
        let specs = sessions.specs.lock().unwrap();
        assert_eq!(specs.len(), 2, "bootstrap + work");
        assert_eq!(specs[0].title, "bootstrap #1 🔨 t1");
        assert_eq!(specs[1].title, "#1 🔨 t1");
    }

    // PlanReview-слот: маркер 🔍 и агент plan-reviewer
    let (u, _, sessions, _) = usecase(vec![task(2, Status::ReviewPlan)], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let specs = sessions.specs.lock().unwrap();
    let work = specs.last().expect("рабочая сессия");
    assert_eq!(work.title, "#2 🔍 t2");
    assert!(
        matches!(work.agent, AgentSlot::Role(Agent::PlanReviewer)),
        "ревью-план спавнится кастомным агентом"
    );
}

#[tokio::test]
async fn live_spawn_writes_branch_cell_from_worktree_name() {
    // #1166: фабрика пишет Branch при спавне — PR-финализация без ручного
    // `--branch` перестаёт рендериться «—» (рид гейтится веткой).
    let (u, board, _sessions, _) = usecase(vec![task(7, Status::InProgress)], PrState::Missing);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1);
    let log = board.log.lock().unwrap().clone();
    let branch = log
        .iter()
        .find(|l| l.starts_with("branch#7="))
        .expect("Branch-ячейка записана фабрикой");
    assert_eq!(branch, "branch#7=work/task-7", "имя ветки ворктри task-env");
    let branch_pos = log.iter().position(|l| l.starts_with("branch#")).unwrap();
    let session_pos = log.iter().position(|l| l.starts_with("session#")).unwrap();
    assert!(
        branch_pos < session_pos,
        "ячейка пишется до привязки сессии (env уже готов)"
    );
}

/// Пять спавнов слота без смены статуса (#1046, порог >4 из домена):
/// эскалация в Needs attention, коммент владельцу и ни одного нового
/// спавна. Пин перенесённой ветки `spawn_precheck`: без него инверсия
/// условия или потеря статуса/коммента не будет замечена.
#[tokio::test]
async fn spawn_loop_escalation_flags_attention_and_notifies_owner() {
    // Arrange
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .loops
        .push((66, Slot::Dev, Status::InProgress, 4));
    state.set_last_seen_status("B", 66, Status::InProgress);
    let (u, board, sessions, _) = usecase_with_state(
        vec![task(66, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(
        out.attention_flagged, 1,
        "пятый спавн без прогресса — эскалация"
    );
    assert_eq!(out.spawns_allowed, 0, "эскалация до гейта — спавна нет");
    assert_eq!(out.spawns_done, 0, "сессия не создана");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#66=NeedsAttention"),
        "строка снята с тика в Needs attention: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#66=") && l.contains("Spawn loop")),
        "владелец получил дайджест петли: {log:?}"
    );
    assert!(
        sessions.specs.lock().unwrap().is_empty(),
        "эскалация не запускает сессию"
    );
}

/// Композиция тика после разнесения `process_row` по хелперам: один проход
/// по смешанной доске отрабатывает все три ветки `decide`, эскалацию петель
/// и кап, не теряя счётчиков и записей на носителе. Пин именно observable
/// исхода — перестановка хелперов без смены поведения тест не ломает, а
/// потеря ветки/счётчика/записи ломает.
#[tokio::test]
async fn one_tick_keeps_all_branch_outcomes_and_carrier_writes() {
    // Arrange
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .loops
        .push((14, Slot::Dev, Status::InProgress, 4));
    state.set_last_seen_status("B", 14, Status::InProgress);
    let mut carrier_row = task(11, Status::UserReview);
    carrier(&mut carrier_row, 11, true);
    let (u, board, sessions, prs) = usecase_with_state(
        vec![
            task(10, Status::InProgress), // Spawn — занимает единственный слот
            carrier_row,                  // Automerge
            task(12, Status::Todo),       // Observe
            task(14, Status::InProgress), // эскалация спавн-петли
            task(15, Status::InProgress), // второй кандидат — удержан капом
        ],
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        },
        state,
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/11".into());

    // Act
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();

    // Assert
    // `rows_total` считается при чтении доски, до построения очереди;
    // весь outcome целиком ловит и потерю ветки, и шум в любом счётчике.
    assert_eq!(
        out,
        TickOutcome {
            rows_total: 5,
            spawns_allowed: 1,
            spawns_done: 1,
            held_cup: 1,
            observed: 1,
            automerge_accepted: 1,
            attention_flagged: 1,
            ..Default::default()
        },
        "весь outcome тика: шум в любом счётчике ломает композицию"
    );
    let specs = sessions.specs.lock().unwrap().clone();
    assert_eq!(specs.len(), 2, "bootstrap + рабочая сессия: {specs:?}");
    assert!(
        specs.iter().all(|s| s.title.contains("#10")),
        "сессии созданы только для строки #10: {specs:?}"
    );
    assert_eq!(prs.merges.lock().unwrap().len(), 1, "один мерж");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("session#10=")),
        "дев-ячейка #10 записана: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.starts_with("status#11")),
        "мерж не трогает статус строки #11: {log:?}"
    );
    assert!(
        log.iter().any(|l| l == "status#14=NeedsAttention"),
        "эскалация #14 записала статус: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#14=") && l.contains("Spawn loop")),
        "эскалация #14 оставила коммент владельцу: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.starts_with("session#14=")),
        "эскалация не создаёт сессию: {log:?}"
    );
}

/// Ревью раунд 2 Low-2: Ok(false) адаптера исполняет ветку «модель уже
/// совпадала» — без action-лога, но с фактом проверки в журнале фейка.
#[tokio::test]
async fn actualize_session_model_honors_gateway_no_change() {
    let fake = FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        switch_model_unchanged: true,
        ..Default::default()
    };
    let (u, _, sessions, _) = fixture_usecase(
        vec![],
        vec![],
        Arc::new(MemState(Mutex::default())),
        Arc::new(FixedClock),
        fake,
    );
    let model = crate::spawn_models::models_fixture()
        .for_stage(Slot::Dev, task(1, Status::InProgress).complexity());
    let changed = u
        .actualize_session_model(&board_plan(), 1, "ses_dev", &model, false)
        .await
        .expect("switch_model");
    assert!(!changed, "совпадающая модель не считается сменой");
    assert_eq!(
        sessions.switched_models.lock().unwrap().len(),
        1,
        "проверка модели была, POST адаптера не было"
    );
}

/// #2878: direct-строка — гейт внутри actualize: гейтвей не пробится
/// вообще (ни свитча, ни POST проверки), вызывающий идёт дальше с
/// Ok(false), как в ветке «модель уже совпадала».
#[tokio::test]
async fn actualize_session_model_skips_direct_without_gateway_probe_2878() {
    let fake = FakeSessions::default();
    let (u, _, sessions, _) = fixture_usecase(
        vec![],
        vec![],
        Arc::new(MemState(Mutex::default())),
        Arc::new(FixedClock),
        fake,
    );
    let model = crate::spawn_models::models_fixture()
        .for_stage(Slot::Dev, task(1, Status::InProgress).complexity());
    let changed = u
        .actualize_session_model(&board_plan(), 1, "ses_dev", &model, true)
        .await
        .expect("direct-skip не ошибка");
    assert!(!changed, "direct не считается сменой модели");
    assert!(
        sessions.switched_models.lock().unwrap().is_empty(),
        "гейтвей не пробится: ни свитча, ни проверки"
    );
}

#[test]
fn stage_prompts_spawned_per_slot() {
    // связка мок-стенда с источником (#1383 круг 3): spawn_prompt обязан
    // нести дословный маркер стадии из STAGE_PROMPTS — на нём
    // классифицирует спавн mock_opencode::stage_action_of_prompt
    let board = BoardPlan {
        board: "B".into(),
        project: "p".into(),
        repo: "a/c".into(),
        checkout: "/tmp/checkout".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
        fast_pair: false,
    };
    let task = Task::new(7, "t".into(), Status::Design);
    for (slot, marker) in crate::pipeline::actions::STAGE_PROMPTS {
        let prompt = crate::pipeline::actions::spawn_prompt(&board, &task, *slot, "ses_pin");
        assert!(
                prompt.contains(marker),
                "spawn_prompt слота {slot:?} потерял маркер «{marker}» — мок-стенд перестанет классифицировать стадию"
            );
    }
}

#[tokio::test]
async fn spawn_prompt_demands_finish_transaction() {
    // Дыра промптинга (владелец 16.11): контракт хода обязан быть в промпте
    // спавна — «засыпает после ответа» + два легальных финала хода
    let board = BoardPlan {
        board: "B".into(),
        project: "p".into(),
        repo: "a/c".into(),
        checkout: "/tmp/checkout".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
        fast_pair: false,
    };
    let task = Task::new(7, "t".into(), Status::Design);
    let prompt = crate::pipeline::actions::spawn_prompt(&board, &task, Slot::Design, "ses_pin");
    assert!(
        prompt.contains("SLEEPS after the reply"),
        "промпт объясняет сон сессии"
    );
    // Элементы четвёртого пункта Turn contract (uwuwu#2316) — по фрагменту на каждый.
    for clause in [
        "still running in the tool's background mode",
        "Waiting is never foreground `sleep`",
        "a polling loop",
        "`nohup ... &`): those forms have no completion notification",
        "lives only while serve",
        "longer than an hour is split into parts",
    ] {
        assert!(
            prompt.contains(clause),
            "промпт потерял элемент Turn contract: «{clause}»"
        );
    }
    assert!(
        prompt.contains("Plan review"),
        "финал хода назван для стадии"
    );
    assert!(
        prompt.contains("Needs attention"),
        "вопрос владельцу — легальный финал"
    );
    assert!(
        prompt.contains("owner_answer"),
        "#1619: возврат по ответу владельца объяснён в промпте спавна"
    );
    // #2788: канон релея — фрагмент сервера и ветки (б)/(в), без пре-поста.
    assert!(
        prompt.contains("the server itself posts the reply verbatim")
            && prompt.contains("do not post your own copy")
            && prompt.contains("NOT relayed")
            && prompt.contains("as a comment in the user channel as before")
            && !prompt.contains("body or thread"),
        "#2788: спавн-промпт потерял канон релея"
    );
    // #2789: носитель session для фабричного task_edit с owner_answer —
    // литерал сессии назван и отказ гейта объяснён до первого отказа.
    assert!(
        prompt.contains("pass session:")
            && prompt.contains("owner_answer but no valid session is refused")
            && prompt.contains("(#2789)"),
        "#2789: спавн-промпт потерял клаузу session в task_edit с owner_answer"
    );
}

#[tokio::test]
async fn spawn_prompt_test_stage_marker_contract() {
    // #1413: дизамбигуация классификации стадий — тест-ревьювер
    // классифицируется по уникальному маркеру `stage=test-reviewer`,
    // tester-промпт его не несёт (у него `stage=tester`). Контракт двух
    // поверхностей пинится на реальном выводе spawn_prompt — дрейф
    // маркеров краснеет на юните, а не на дорогом прогоне стенда.
    let board = BoardPlan {
        board: "B".into(),
        project: "p".into(),
        repo: "a/c".into(),
        checkout: "/tmp/checkout".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
        fast_pair: false,
    };
    let tester_prompt = crate::pipeline::actions::spawn_prompt(
        &board,
        &Task::new(8, "t".into(), Status::Testing),
        Slot::Test,
        "ses_pin",
    );
    assert!(
        !tester_prompt.contains("stage=test-reviewer"),
        "tester-промпт без stage-маркера тест-ревьювера"
    );

    // чекпойнт pass тестировщика: развилка по (tester)-коммитам названа
    assert!(
        tester_prompt.contains("Testing review") && tester_prompt.contains("(tester) commits"),
        "finish-инструкция тестировщика несёт чекпойнт pass: {tester_prompt}"
    );
    let test_review_prompt = crate::pipeline::actions::spawn_prompt(
        &board,
        &Task::new(9, "t".into(), Status::ReviewTesting),
        Slot::TestReview,
        "ses_pin",
    );
    assert!(
        test_review_prompt.contains("stage=test-reviewer"),
        "stage-маркер тест-ревьювера в промпте: {test_review_prompt}"
    );
    assert!(
        test_review_prompt.contains("«Review»") && test_review_prompt.contains("«Testing»"),
        "finish-инструкция тест-ревьювера называет оба вердикт-статуса: {test_review_prompt}"
    );
}

#[tokio::test]
async fn spawn_backlog_fills_cap_without_deadlock() {
    // #1244 (CUP-дедлок): 10 строк-кандидатов без сессий, cap 7 —
    // очередь НЕ держит кап сама на себя: 7 спавнов проходят
    // (busy=0 + состоявшиеся спавны тика), 3 ждут следующего тика.
    // Старая формула считала кандидатов активными: 10 ≥ 7 → held
    // всем навечно, ни один спавн (прод 23:15 UTC: spawns=0, held=24).
    let rows: Vec<Task> = (100..110u64).map(|n| task(n, Status::InProgress)).collect();
    let (u, _, _sessions, _) = usecase(rows, PrState::Missing);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.spawns_done, 7,
        "бэклог заполняет кап без самоблокировки"
    );
    assert_eq!(out.held_cup, 3, "излишек ждёт следующего тика");
}

#[tokio::test]
async fn failed_spawn_does_not_charge_loop_or_cooldown() {
    // 15.11, #1151 (high): временный отказ спавна (бюджет 10/ч) не должен
    // заряжать луп-счётчик (3 отказа = ложная эскалация) и кулдаун слота —
    // заряжаем только состоявшийся спавн
    let sessions = Arc::new(FailingCreate);
    let state = Arc::new(MemState(Mutex::default()));
    let (mut u, _, _, _) = usecase(vec![task(40, Status::InProgress)], PrState::Missing);
    u.sessions = Arc::new(SessionRouter::uniform(sessions.clone()));
    u.state = state.clone();
    for round in 0..4 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.spawns_done, 0, "круг {round}: спавн не состоялся");
        assert_eq!(out.attention_flagged, 0, "круг {round}: без эскалации");
    }
    assert!(
        state.0.lock().unwrap().loops.is_empty(),
        "failed-спавны не заряжают луп-счётчик"
    );
}

#[tokio::test]
async fn spawn_held_when_live_session_in_env_dir() {
    // сирота спавна/клейм в гонке с тиком: дев-сессия живёт в env строки
    // при пустой ячейке — второй источник держит дублирующий спавн (#1150)
    let sessions = FakeSessions::with_env_session("ses_orphan", "/tmp/env/50", "", "", 2000);
    let (u, board, sessions, _) = usecase_with_sessions(
        vec![task(50, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавн поверх живой сессии env не состоялся"
    );
    assert_eq!(out.held_live, 1, "гард держит и считает hold");
    assert_eq!(out.spawns_done, 0);
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("session#50")),
        "ячейка не перезаписана"
    );
}

#[tokio::test]
async fn spawn_held_when_live_session_in_repo_worktree() {
    // The rollout layout: a live pinned developer session in repo/ holds
    // the spawn through the tick guard, not only in the domain unit test.
    let sessions =
        FakeSessions::with_env_session("ses_live_repo", "/tmp/env/50/repo", "developer", "", 2000);
    let (u, board, sessions, _) = usecase_with_sessions(
        vec![task(50, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавн поверх живой сессии в repo/ не состоялся"
    );
    assert_eq!(out.held_live, 1, "гард держит и считает hold");
    assert_eq!(out.spawns_done, 0);
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("session#50")),
        "ячейка не перезаписана"
    );
}

#[tokio::test]
async fn spawn_allowed_when_env_session_finished() {
    // финал хода (outcome succeeded) — спавн нового раунда не держится
    let sessions = FakeSessions::with_env_session("ses_done", "/tmp/env/51", "", "succeeded", 2000);
    let (u, _, sessions, _) = usecase_with_sessions(
        vec![task(51, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "завершённая сессия спавну не мешает");
    assert_eq!(out.held_live, 0);
    assert_eq!(sessions.spawned.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn stage_spawn_carries_model_from_server_map() {
    // #1154 (решение владельца 17.11): модель спавна — карта сервера
    // (SpawnModels), каждый спавн несёт её в теле сессии; деф-файлы
    // агентов моделей не несут. Дев-семья с #1300 — developer-ключ
    // (flash), bootstrap — default-ключ (#1833: common).
    // Arrange
    let (u, _, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(out.spawns_done, 1, "спавн стадии состоялся");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 2, "bootstrap + work");
    let work_want = uwuwu_domain::SpawnModel::parse(&flash_raw()).unwrap();
    let boot_want = uwuwu_domain::SpawnModel::parse(&common_raw()).unwrap();
    for spec in specs.iter() {
        let want = if spec.bootstrap {
            &boot_want
        } else {
            &work_want
        };
        assert_eq!(spec.model, want.model, "модель спавна = карта сервера");
        assert_eq!(spec.variant, want.variant, "вариант из карты");
    }
}

#[tokio::test]
async fn high_complexity_shifts_stage_spawn_model_by_one_level() {
    // #1689: сложность — отдельная ось; дев со сложной задачей уходит
    // с flash на common, bootstrap (default) остаётся на common (#1833).
    let mut row = task(1, Status::InProgress);
    row.set_complexity(uwuwu_domain::Complexity::High);
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![row],
        Vec::new(),
        Arc::new(MemState::empty()),
        Arc::new(FixedClock),
        FakeSessions::new(),
        explicit_models(),
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.spawns_done, 1, "спавн стадии состоялся");
    let specs = sessions.specs.lock().unwrap();
    let work = specs
        .iter()
        .find(|s| !s.bootstrap)
        .expect("рабочая сессия в спеках");
    let want = uwuwu_domain::SpawnModel::parse(&common_raw()).expect("common-алиас");
    assert_eq!(work.model, want.model, "дев: flash→common (+1)");
    let boot = specs.iter().find(|s| s.bootstrap).expect("bootstrap");
    let common = uwuwu_domain::SpawnModel::parse(&common_raw()).unwrap();
    assert_eq!(boot.model, common.model, "bootstrap без сдвига");
}

// ===== Тайтлы вневых ролей — эмодзи-маркер (#1212): спавн-тайтл каждой
// роли несёт маркер таблицы Agent::emoji; если маппинг отломают — тест падает.

#[tokio::test]
async fn dreamer_title_carries_marker() {
    // 🌙 в тайтле дример-сессии пост-обработки (кандидат: финал + токены + idle)
    use std::sync::atomic::{AtomicU64, Ordering};
    struct FarClock(AtomicU64);
    impl crate::ports::Clock for FarClock {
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
    let sessions = Arc::new(FakeSessions::with_finished("dev", "готово"));
    let dreamer_state = Arc::new(MemState(Mutex::default()));
    dreamer_state.mark_dreamer_sessions_seeded();
    let u = crate::pipeline::dreamer::DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: dreamer_state,
        clock: Arc::new(FarClock(AtomicU64::new(2_000_000))), // > idle-порога 30 мин
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup: 7,
        peak: PeakWindow::default(),
        tasks: None,
    };
    assert_eq!(u.tick().await.unwrap(), 1);
    let specs = sessions.specs.lock().unwrap();
    let spec = specs.last().expect("дример-сессия");
    assert_eq!(
        spec.title,
        format!("{} дример ses_live_dev", Agent::Dreamer.emoji())
    );
    assert!(matches!(spec.agent, AgentSlot::Role(Agent::Dreamer)));
}

#[tokio::test]
async fn review_and_test_spawns_carry_map_models_per_agent() {
    // Low-пин ревью R5: for_agent-ветка spawn_stage_inner (PlanReview/
    // ResultReview/Test) — модель каждой роли из карты, не дефолт.
    // Arrange: по строке на стадию без сессии слота
    let cases = [
        (Status::ReviewPlan, "plan-reviewer", &smart_raw()),
        (Status::ReviewResult, "code-quality-reviewer", &smart_raw()),
        (Status::Testing, "tester", &flash_raw()),
    ];
    for (status, agent_name, raw) in cases {
        let (u, _, sessions, _) = usecase(vec![task(5, status)], PrState::Missing);
        let want = uwuwu_domain::SpawnModel::parse(raw).unwrap();

        // Act
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

        // Assert
        assert_eq!(out.spawns_done, 1, "{agent_name}: спавн состоялся");
        let specs = sessions.specs.lock().unwrap();
        let work = specs
            .iter()
            .find(|s| !s.bootstrap)
            .expect("рабочая сессия в спеках");
        assert_eq!(work.model, want.model, "{agent_name}: модель из карты");
        assert_eq!(work.variant, want.variant, "{agent_name}: вариант из карты");
    }
}

#[tokio::test]
async fn stale_env_session_does_not_hold_spawn() {
    // зомби-страховка: ход без финала и след протух за окно — спавн идёт
    // (луп-гвард каппирует повтор, строка не зависает навсегда)
    let sessions = FakeSessions::with_env_session(
        "ses_zombie",
        "/tmp/env/53",
        "",
        "",
        1_000_000, // now 20_000_000 — след старше окна 2ч
    );
    let (u, _, sessions, _) = tick_with_clock(
        vec![task(53, Status::InProgress)],
        sessions,
        Arc::new(MemState(Mutex::default())),
        Arc::new(LateClock),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "протухший след спавн не держит");
    assert_eq!(out.held_live, 0);
    assert_eq!(sessions.spawned.lock().unwrap().len(), 2);
}

/// Hold префлайта на plain-спавне (#2519): create рабочей сессии
/// отклонён McpPreflight — не actions_failed, не спавн, ячейка пуста,
/// луп-гвард не заряжен; bootstrap при этом проходит (пробой не покрыт).
#[tokio::test]
async fn mcp_preflight_hold_blocks_plain_spawn_without_charges() {
    // Arrange
    let state = Arc::new(MemState(Mutex::default()));
    let (u, board, sessions, _) = usecase_with_state(
        vec![task(67, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    sessions
        .create_preflight_fails
        .store(true, Ordering::SeqCst);

    // Act
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert
    assert_eq!(out.held_mcp_preflight, 1, "холд учтён счётчиком исхода");
    assert_eq!(out.actions_failed, 0, "hold — не провал действия");
    assert_eq!(out.spawns_done, 0, "рабочая сессия не создана");
    let specs = sessions.specs.lock().unwrap();
    assert!(
        specs.iter().all(|s| s.bootstrap),
        "создана только bootstrap-сессия (task-env), рабочей нет: {specs:?}"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("session#67=")),
        "ячейка сессии не записана: {log:?}"
    );
    assert!(
        state.spawn_loop("B", 67, Slot::Dev).is_none(),
        "луп-гвард не заряжен отказом префлайта"
    );
}

/// #3400: исполнитель «не знает» свежесозданную bootstrap-сессию на
/// run_command (create и команда ушли к разным opencode за одним
/// туннелем). Первая bootstrap теряется `lost` раз, дальше отвечает.
struct LostBootstrap(Arc<FakeSessions>, std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl crate::ports::AgentSessionGateway for LostBootstrap {
    async fn create_session(
        &self,
        spec: &crate::ports::SessionSpec,
    ) -> crate::error::UsecaseResult<String> {
        self.0.create_session(spec).await
    }
    async fn prompt(&self, session: &str, text: &str) -> crate::error::UsecaseResult<()> {
        self.0.prompt(session, text).await
    }
    async fn run_command(
        &self,
        s: &str,
        n: &str,
        a: &str,
        b: u64,
    ) -> crate::error::UsecaseResult<()> {
        if self
            .1
            .try_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |v| v.checked_sub(1),
            )
            .is_ok()
        {
            return Err(crate::error::UsecaseError::SessionNotFound(format!(
                "shell {s}: HTTP 404 Not Found"
            )));
        }
        self.0.run_command(s, n, a, b).await
    }
    async fn liveness(&self, s: &str) -> crate::ports::Liveness {
        self.0.liveness(s).await
    }
    async fn delete_session(&self, s: &str) -> crate::error::UsecaseResult<()> {
        self.0.delete_session(s).await
    }
    async fn last_activity_ms(&self, s: &str) -> crate::error::UsecaseResult<Option<u64>> {
        self.0.last_activity_ms(s).await
    }
    async fn last_assistant_reply(
        &self,
        s: &str,
    ) -> crate::error::UsecaseResult<Option<crate::ports::AssistantReply>> {
        self.0.last_assistant_reply(s).await
    }
    async fn list_sessions(&self) -> crate::error::UsecaseResult<Vec<crate::ports::SessionInfo>> {
        self.0.list_sessions().await
    }
    async fn export_session(&self, s: &str) -> crate::error::UsecaseResult<String> {
        self.0.export_session(s).await
    }
}

#[tokio::test]
async fn spawn_retries_once_when_bootstrap_session_is_lost_3400() {
    use std::sync::atomic::AtomicUsize;
    for (lost, spawns, created) in [(1, 1, 3), (usize::MAX, 0, 2)] {
        let inner = Arc::new(FakeSessions::new());
        let (mut u, _, _, _) = usecase(vec![task(3400, Status::InProgress)], PrState::Missing);
        u.sessions = Arc::new(SessionRouter::uniform(Arc::new(LostBootstrap(
            inner.clone(),
            AtomicUsize::new(lost),
        ))));
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.spawns_done, spawns, "lost={lost}");
        assert_eq!(
            inner
                .specs
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.bootstrap)
                .count(),
            2,
            "lost={lost}: вторая bootstrap-сессия после потери первой"
        );
        assert_eq!(
            inner.specs.lock().unwrap().len(),
            created,
            "lost={lost}: рабочая сессия создана только при удавшемся повторе"
        );
    }
}

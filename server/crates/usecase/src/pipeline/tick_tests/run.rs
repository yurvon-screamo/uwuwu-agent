//! Оркестрация тика: мульти-доски, сбои чтения, observe, PR-ячейка,
//! луп-гварды и env-директория.

use super::*;

#[tokio::test]
async fn observe_never_touches_ports() {
    let (u, board, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);
    let out = u.run(&plan(Mode::Observe, 7)).await.unwrap();
    assert_eq!(out.spawns_allowed, 1);
    assert_eq!(out.spawns_done, 0);
    assert!(board.log.lock().unwrap().is_empty(), "мутаций доски нет");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавнов нет");
}

#[tokio::test]
async fn branchless_pr_cell_is_not_probed_and_waits_for_owner() {
    // #1155 + #1232: безветочная ячейка (Artifact) — мержить нечего, тик
    // строку не прощупывает (никаких probe/bounce/Done) — она ждёт владельца
    // в Review; URL при этом виден на карточке (fm, см. e2e tools_tests).
    // До #1232 исходом был Done «без PR» — класс ложного Done закрыт гейтом.
    let mut t = task(8, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_artifact(PrUrl::parse("https://github.com/a/c/pull/9").unwrap());
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(vec![t], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty(),
        "нечего мержить — probe не зовётся"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#8")),
        "строка ждёт владельца — статус не меняется"
    );
    assert!(!log.iter().any(|l| l.contains("close#8")));
}

#[tokio::test]
async fn branchless_real_pull_url_also_waits_for_owner() {
    // #1155 (пин 52fda41, семантика #1232): даже РЕАЛЬНЫЙ github pull-URL
    // на безветочной строке не мерж-гейт — ветки нет, кодовый цикл не начат;
    // строка ждёт владельца (PR виден на карточке — fm рендерит Artifact),
    // данные чинятся у источника (#1166 — фабрика пишет Branch при спавне)
    let mut t = task(9, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_artifact(PrUrl::parse("https://github.com/a/c/pull/9").unwrap());
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        },
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty() && prs.merges.lock().unwrap().is_empty(),
        "без ветки кодового цикла нет — probe/merge не зовутся"
    );
    let log = board.log.lock().unwrap();
    assert!(!log.iter().any(|l| l.contains("status#9")));
    assert!(!log.iter().any(|l| l.contains("close#9")));
}

#[tokio::test]
async fn artifact_url_with_branch_waits_for_owner() {
    // #1286: docs-only с фабричной веткой и артефакт-URL (wiki — инстанс
    // #1159) в PR-ячейке — гейт не пускает строку в automerge-пробу:
    // probe не зовётся, bounce «ветка есть, PR не найден» не случается,
    // строка ждёт владельца в Review. Интеграционный провод доменного
    // гейта (decide → Observe) до мок-hubа: на master тест был красным
    // (Automerge → probe → bounce).
    let mut t = task(21, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_branch(BranchName::parse("work/task-1159").unwrap());
    f.open_pr(PrUrl::parse("https://github.com/a/c/wiki/Runbook").unwrap())
        .unwrap();
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(vec![t], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty(),
        "URL не PR-формы — проба не зовётся вовсе"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#21") || l.contains("comment#21")),
        "docs-only с веткой не бончится: {log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("close#21")));
}

#[tokio::test]
async fn observe_does_not_charge_spawn_loops() {
    // Инцидент #1046 (15.11): observe-тики заряжали счётчик спавн-петли
    // (set_spawn_loop звался до Live-гейта) — live эскалировал строку
    // в Needs attention первым же спавном.
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, _, _) = usecase_with_state(
        vec![task(11, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out = u.run(&plan(Mode::Observe, 7)).await.unwrap();
    assert_eq!(out.spawns_allowed, 1, "решение логируется");
    assert!(
        state.0.lock().unwrap().loops.is_empty(),
        "observe не пишет счётчики петель"
    );
}

#[tokio::test]
async fn status_journey_resets_loop_counter() {
    // Счётчик (In Progress, 2) пережил путь IP→Design→Ревью плана→IP:
    // без сброса при наблюдении строки в другом статусе первый же
    // спавн после возврата эскалирует (инцидент #1046).
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .loops
        .push((12, Slot::Dev, Status::InProgress, 2));

    // тик, пока строка в Design: счётчик dev-слота устарел — сброс
    let (u, _, _, _) = usecase_with_state(
        vec![task(12, Status::Design)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        !state
            .0
            .lock()
            .unwrap()
            .loops
            .iter()
            .any(|(n, slot, _, _)| *n == 12 && *slot == Slot::Dev),
        "счётчик dev-слота чужого статуса сброшен"
    );

    // возврат в In Progress: спавн чистый, без эскалации
    let (u2, board, _, _) = usecase_with_state(
        vec![task(12, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "спавн прошёл");
    assert_eq!(out.attention_flagged, 0, "эскалации нет");
    assert!(board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("session#12=")));
}

#[tokio::test]
async fn prune_skipped_when_a_board_read_fails() {
    // дельта R3-L2: непрочитанная доска → её строки не в live-наборе;
    // prune откладывается, счётчики живых строк доски не стираются
    let inner = MemStateInner {
        analys_loops: vec![(1, Status::Analys, 2)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeMultiBoard {
        // #1 в Review Analys: мимо волны и мимо stale-сброса — тик изменяет
        // только prune, который при сбое B2 откладывается
        boards: vec![
            (
                "B1".into(),
                vec![titled(1, "живая застрявшая", Status::ReviewAnalys)],
            ),
            ("B2".into(), vec![titled(2, "живая вторая", Status::Analys)]),
        ],
        fail_reads: vec!["B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "p".into(),
                board: "B1".into(),
                checkout: "/c1".into(),
            },
            AnalystBoard {
                project: "p".into(),
                board: "B2".into(),
                checkout: "/c2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    u.tick().await.unwrap();
    assert!(
        state
            .0
            .lock()
            .unwrap()
            .analys_loops
            .iter()
            .any(|(n, _, r)| *n == 1 && *r == 2),
        "счётчик живой строки прочитанной доски B1 не стёрт (prune отложен из-за сбоя B2)"
    );
}

#[tokio::test]
async fn task_close_resolves_board_of_the_row_multiboard() {
    // регресс-пин #1135 (живой прогон): вердикт аналитика «дубль/мусор →
    // task_close not_planned» обязан работать на любой доске волны
    // (мультиборд C3), а не только на первой доске конфига. Живой факт:
    // close(number) резолвит первую доску конфига и падает «строка #N
    // не на доске «Задачи uwuwu»» для строк второй доски — дубль
    // остаётся в Analys, цикл-гвард эскалирует владельцу.
    // Ожидаемое поведение: close резолвит доску строки (или идемпотентно
    // Done на всех досках конфига) и закрывает строку второй доски.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
        unreadable: false,
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![
            ("uwuwu".into(), "B1".into()),
            ("demo-project".into(), "B2".into()),
        ],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;
    writer
        .close(5, true)
        .await
        .expect("close строки второй доски волны — вердикт аналитика «дубль»");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|e| e == "status#5=Done"),
        "строка дубля на второй доске переведена в Done, лог: {log:?}"
    );
    assert!(
        log.iter().all(|e| !e.contains("status#1=")),
        "строки первой доски close не трогает, лог: {log:?}"
    );
}

#[tokio::test]
async fn task_close_row_on_first_board_still_closes_there() {
    // ветка скан-цикла close (#1135): строка первой доски конфига
    // закрывается как раньше — мультиборд-скан не сломал старое поведение.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
        unreadable: false,
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![
            ("uwuwu".into(), "B1".into()),
            ("demo-project".into(), "B2".into()),
        ],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;

    // Act
    writer
        .close(1, false)
        .await
        .expect("close строки первой доски");

    // Assert
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|e| e == "status#1=Done"),
        "строка первой доски переведена в Done на её доске, лог: {log:?}"
    );
    assert!(
        log.iter().all(|e| !e.contains("status#5=")),
        "вторая доска close не трогает, лог: {log:?}"
    );
}

#[tokio::test]
async fn task_close_missing_row_is_a_loud_error_without_mutations() {
    // ветка скан-цикла close (#1135): строки нет ни на одной доске
    // конфига — громкая ошибка, ни одна доска не мутирована.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
        unreadable: false,
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![
            ("uwuwu".into(), "B1".into()),
            ("demo-project".into(), "B2".into()),
        ],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;

    // Act
    let result = writer.close(99, true).await;

    // Assert
    let err = result.unwrap_err().to_string();
    assert!(err.contains("#99"), "отказ называет искомую строку: {err}");
    let log = board.log.lock().unwrap();
    assert!(
        log.is_empty(),
        "промах close не мутирует доски, лог: {log:?}"
    );
}

#[tokio::test]
async fn task_close_silent_done_of_empty_row_is_refused() {
    // #2497 UC-1: pre-dev строка (пустые PR/Branch/результат) молча
    // в Done не закрывается — громкий отказ с маркером и рецептом,
    // доска не мутирована. Явное отклонение (причина) проводит.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
        unreadable: false,
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![
            ("uwuwu".into(), "B1".into()),
            ("demo-project".into(), "B2".into()),
        ],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;

    let err = writer
        .close(5, false)
        .await
        .expect_err("молчаливое Done пустой строки отказывается");
    let err = err.to_string();
    assert!(err.contains("#2497"), "отказ назван маркером: {err}");
    assert!(err.contains("#5"), "отказ называет строку: {err}");
    assert!(
        err.contains("not_planned"),
        "рецепт называет отклонение: {err}"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "отказ до мутаций — статус не тронут"
    );

    writer
        .close_with_reason(5, false, Some("дубль волны"))
        .await
        .expect("явная причина проводит отклонение");
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "status#5=Done"),
        "строка закрыта с причиной"
    );
}

/// Писатель поверх CloseBoard на одной доске (Low тест-ревью #2497:
/// клаузы гарда ниже — отдельные тесты со своими именами).
fn close_writer(
    board: &Arc<CloseBoard>,
    board_name: &str,
) -> crate::tasks::write::TaskWriteUseCase {
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), board_name.into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    }
}

fn unreadable_board() -> Arc<CloseBoard> {
    Arc::new(CloseBoard {
        boards: vec![("B3".into(), vec![5])],
        log: Mutex::default(),
        unreadable: true,
    })
}

#[tokio::test]
async fn task_close_unreadable_row_silent_refused_loudly_without_mutations() {
    // #2497 (пин tester, Low тест-ревью: одна клауза): молчаливый путь
    // на нечитаемой строке — громкий отказ с маркером и исходной
    // причиной чтения, доска не мутирована.
    use crate::tasks::write::TaskWriter;
    let board = unreadable_board();
    let writer = close_writer(&board, "B3");

    let err = writer
        .close(5, false)
        .await
        .expect_err("молчаливое закрытие нечитаемой строки отказывается");
    let err = err.to_string();
    assert!(err.contains("#2497"), "отказ назван маркером: {err}");
    assert!(
        err.contains("носитель недоступен"),
        "исходная причина чтения в отказе: {err}"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "отказ до мутаций — статус не тронут"
    );
}

#[tokio::test]
async fn task_close_whitespace_reason_is_not_an_explanation() {
    // #2497 (пин tester, Low тест-ревью: одна клауза): пробельная
    // причина модалки отклонением не считается — пустая читаемая
    // строка судится как молчаливое закрытие, без мутаций.
    use crate::tasks::write::TaskWriter;
    let board = Arc::new(CloseBoard {
        boards: vec![("B2".into(), vec![5])],
        log: Mutex::default(),
        unreadable: false,
    });
    let writer = close_writer(&board, "B2");

    let err = writer
        .close_with_reason(5, false, Some("  "))
        .await
        .expect_err("пробельная причина — не отклонение");
    assert!(
        err.to_string().contains("#2497"),
        "пробельная причина судится как молчаливое закрытие: {err}"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "отказ до мутаций — статус не тронут"
    );
}

#[tokio::test]
async fn task_close_not_planned_passes_without_reading_row() {
    // #2497 (пин tester, Low тест-ревью: одна клауза): явное
    // отклонение not_planned чтения строки не платит — проходит
    // даже на нечитаемой доске.
    use crate::tasks::write::TaskWriter;
    let board = unreadable_board();
    let writer = close_writer(&board, "B3");

    writer
        .close(5, true)
        .await
        .expect("not_planned проходит без чтения строки");
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "status#5=Done"),
        "строка закрыта явным отклонением"
    );
}

#[tokio::test]
async fn task_close_with_reason_passes_without_reading_row() {
    // #2497 (пин tester, Low тест-ревью: одна клауза): непустая
    // причина модалки чтения строки не платит — проходит даже на
    // нечитаемой доске.
    use crate::tasks::write::TaskWriter;
    let board = unreadable_board();
    let writer = close_writer(&board, "B3");

    writer
        .close_with_reason(5, false, Some("дубль"))
        .await
        .expect("причина модалки проходит без чтения строки");
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "status#5=Done"),
        "строка закрыта с причиной"
    );
}

#[tokio::test]
async fn enrichment_failure_skips_row() {
    // отказ enrichment (#1163): строка пропущена тиком — решение по
    // невидимым ячейкам не принимается, дубль-спавн не случается
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task(57, Status::InProgress)]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: true,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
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
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock: Arc::new(FixedClock),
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
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.enrich_skipped, 1, "строка пропущена, не решена");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавна по невидимым ячейкам нет"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "доска не мутируется по неполным данным"
    );
}

#[test]
fn env_repo_dir_formula_is_pinned() {
    // Both path forms come from one place: the guard takes the env root,
    // the work session starts in the repo worktree.
    assert_eq!(board_plan().env_dir(50), "/tmp/env/50");
    assert_eq!(board_plan().env_repo_dir(50), "/tmp/env/50/repo");
    assert_eq!(board_plan().env_dir(1), "/tmp/env/1");
    assert_eq!(board_plan().env_repo_dir(1), "/tmp/env/1/repo");
}

/// Транспортный отказ executor'а — факт тика поимённо (#1312): громкость
/// (порог/анти-повтор) и ТГ-сигнал живут в tick_loop (main.rs), тик несёт
/// имена отказавших — один источник факта, дубль-детекции нет.
#[tokio::test]
async fn executor_failure_lands_in_outcome_by_name() {
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![]),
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
    let sessions = Arc::new(FakeSessions {
        list_fails: true,
        ..FakeSessions::new()
    });
    let u = TickUseCase {
        board,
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
        clock: Arc::new(FixedClock),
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
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.executors_failed,
        vec!["default".to_string()],
        "отказ union-скана — имя executor'а в outcome"
    );
}

/// Отказ named-исполнителя изолирован от здорового пира (#1263-карта,
/// #1312): в отказ-список попадает только реальный виновник — сигнал
/// громкости не назовёт здорового.
#[tokio::test]
async fn named_executor_failure_is_isolated_from_healthy_peer() {
    let default_gw = Arc::new(FakeSessions::new());
    let named_gw = Arc::new(FakeSessions {
        list_fails: true,
        ..FakeSessions::new()
    });
    let u = TickUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: Vec::default(),
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        }),
        sessions: Arc::new(SessionRouter::new(
            "node-a",
            default_gw.clone(),
            vec![(
                "game-project".to_string(),
                named_gw.clone() as Arc<dyn AgentSessionGateway>,
            )],
            std::collections::HashMap::from([(
                "game-project".to_string(),
                named_gw.clone() as Arc<dyn AgentSessionGateway>,
            )]),
        )),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock: Arc::new(FixedClock),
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
    let out = u.run(&routed_plan(Mode::Live)).await.unwrap();
    assert_eq!(
        out.executors_failed,
        vec!["game-project".to_string()],
        "здоровый пир не попадает в отказ-список"
    );
}

/// 502 одной доски не роняет тик (#1503): строки здоровой доски прочитаны
/// и обработаны (decide по прочитанным), упавшая — warn-событие
/// (board.read_failed) + имя в outcome; ретрай — следующий тик (poll 180 c).
#[tokio::test]
async fn one_board_read_failure_does_not_kill_tick() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            (
                "B1".into(),
                vec![task(1, Status::Todo), task(2, Status::Todo)],
            ),
            ("B2".into(), vec![task(3, Status::Todo)]),
        ],
        fail_reads: vec!["B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = multi_board_usecase(board);
    let out = u
        .run(&two_board_plan(Mode::Live))
        .await
        .expect("фейл одной доски не роняет тик");
    assert_eq!(
        out.boards_failed,
        vec!["B2".to_string()],
        "фейл доски — имя в outcome"
    );
    assert_eq!(
        out.rows_total, 2,
        "строки здоровой доски посчитаны, упавшей — нет"
    );
    assert_eq!(out.observed, 2, "decide прошёл по строкам здоровой доски");
}

/// Полный отказ чтения — громкий tick.failed сохраняется (#1503):
/// изоляция не маскирует полный отказ «успешным» пустым тиком.
#[tokio::test]
async fn total_board_read_failure_is_loud_tick_failed() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            ("B1".into(), vec![task(1, Status::Todo)]),
            ("B2".into(), vec![task(2, Status::Todo)]),
        ],
        fail_reads: vec!["B1".into(), "B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = multi_board_usecase(board);
    let err = u
        .run(&two_board_plan(Mode::Live))
        .await
        .expect_err("полный отказ — Err наверх (tick.failed)");
    let msg = err.to_string();
    assert!(
        msg.contains("B1") && msg.contains("B2"),
        "ошибка называет все упавшие доски: {msg}"
    );
}

/// Форма инцидента 22–23.11 (наблюдение прода): падает несколько досок,
/// но не все — тик выживает, outcome называет весь состав упавших
/// (#1503; ~50% запросов — 502, состав падающих досок меняется между
/// прогонами).
#[tokio::test]
async fn several_boards_read_failure_tick_survives_with_full_composition() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            (
                "B1".into(),
                vec![task(1, Status::Todo), task(2, Status::Todo)],
            ),
            ("B2".into(), vec![task(3, Status::Todo)]),
            (
                "B3".into(),
                vec![task(4, Status::Todo), task(5, Status::Todo)],
            ),
        ],
        fail_reads: vec!["B2".into(), "B3".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let mut plan = two_board_plan(Mode::Live);
    plan.boards.push(BoardPlan {
        project: "p3".into(),
        board: "B3".into(),
        repo: "a/c".into(),
        checkout: "/tmp/c3".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
    });
    let u = multi_board_usecase(board);
    let out = u
        .run(&plan)
        .await
        .expect("падение двух досок из трёх не роняет тик");
    assert_eq!(
        out.boards_failed,
        vec!["B2".to_string(), "B3".to_string()],
        "outcome называет весь состав упавших, порядок — порядок плана"
    );
    assert_eq!(out.rows_total, 2, "посчитаны строки только здоровой доски");
    assert_eq!(out.observed, 2, "decide прошёл по строкам здоровой доски");
}

/// Пустой план — легитимный пустой тик (#1503): гвард полного отказа
/// не триггерит на плане без досок («boards.is_empty()» сам по себе —
/// не отказ).
#[tokio::test]
async fn empty_plan_is_legit_empty_tick_without_guard_trip() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![],
        fail_reads: vec![],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let mut plan = two_board_plan(Mode::Live);
    plan.boards.clear();
    let u = multi_board_usecase(board);
    let out = u
        .run(&plan)
        .await
        .expect("план без досок — Ok, гвард не срабатывает");
    assert!(
        out.boards_failed.is_empty(),
        "упавших досок нет — изоляции здесь нет и быть не должно"
    );
    assert_eq!(out.rows_total, 0, "строк нет");
}

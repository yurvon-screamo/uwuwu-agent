//! Гейт незавершённой компакции (#1857) и сцены компакт-прохода.

use super::*;

/// Главный сценарий #1857: тишина при живой сессии — незавершённая
/// компакция. Сталл-механика не применяется: ни пингов, ни эскалации,
/// ни парковки; раунд не пишется; сигнал — счётчик гейта. Красный до
/// фикса: строка паркуется в Needs attention по мёртвому шаблону.
#[tokio::test]
async fn compaction_running_silence_holds_row_without_pings_or_parking() {
    const NOW: u64 = 100_000_000;
    let (board, state, _sessions, u) = compaction_stall_fixture(Some(NOW - 25 * 60_000), None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "компакция-тишина видима в счётчике гейта"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации по компакции нет");
    assert_eq!(out.stall_pings, 0, "автопинг на компакции не отправляется");
    assert_eq!(
        out.soft_pings, 0,
        "мягкий пинг на компакции не отправляется"
    );
    assert_eq!(
        state.0.lock().unwrap().stalls.len(),
        2,
        "каунтеры раунда не растут — компакция не сталл-раунд"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется: компакция — не мёртвый сталл"
    );
    assert!(
        board.comments.is_empty(),
        "коммент-пингов нет — владелец не будится"
    );
}

/// Компакция-гейт старше лимитного (#1857): сцена с исчерпанным окном
/// квоты И маркером компакции — сигнал компакции, лимитная пауза не
/// срабатывает и проба квоты не тратится (причина тишины сессии
/// точнее провайдерного окна). После завершения компакции строку
/// возьмёт лимитный гейт следующим тиком.
#[tokio::test]
async fn compaction_gate_precedes_limit_gate() {
    const NOW: u64 = 100_000_000;
    let quota = Arc::new(FakeQuota::new(FakeQuotaState::Exhausted));
    let (_board, _state, _sessions, u) =
        compaction_stall_fixture(Some(NOW - 25 * 60_000), Some(quota.clone()));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "компакция-тишина классифицирована компакцией"
    );
    assert_eq!(out.limit_paused, 0, "лимитная пауза не сработала");
    assert_eq!(
        quota.calls.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "гейт до квоты: проба квоты на компакции не тратится"
    );
}

/// Err пробы маркера — сталл-проход строки откладывается громко
/// (срез честности #1281): вердикт тишины без маркера недостоверен,
/// эскалация по нему — та же ложная парковка, против которой гейт.
#[tokio::test]
async fn compaction_probe_err_defers_row_pass() {
    let (board, state, sessions, _u) = compaction_stall_fixture(None, None);
    sessions.compaction_fails.store(true, Ordering::SeqCst);
    let u = quota_stall_usecase(board.clone(), sessions, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.probe_failed, 1,
        "Err пробы маркера — проход отложен громко"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации по недостоверной пробе нет");
    assert_eq!(out.compaction_running, 0, "сигнал компакции не выдаётся");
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

/// Проба маркера компакции живёт только на сталл-решении (#1857,
/// ревью Common-1): строка в свежей тишине (ниже мягкого гейта) не
/// доходит до сталл-прохода — маркер в хвосте пробу не дёргает.
/// Гейт, поднятый выше порогов тишины, красит тестом: лишний
/// HTTP-зов на каждую строку каждый тик и сигнал на здоровых
/// компакциях (прецедент limit_probe_runs_only_at_stall_decision).
#[tokio::test]
async fn compaction_probe_skipped_while_silence_below_gate() {
    const NOW: u64 = 100_000_000;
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
        // тишина 5 минут — ниже мягкого гейта тишины
        activity_ms: Some(NOW - 5 * 60_000),
        idle_reply: true,

        // маркер стоит: лишний вызов пробы виден даже на свежей строке
        compaction_ms: Mutex::new(Some(NOW - 5 * 60_000)),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(
        board,
        sess.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.compaction_calls.load(Ordering::SeqCst),
        0,
        "свежая строка не доходит до сталл-решения — проба маркера не зовётся"
    );
    assert_eq!(
        out.compaction_running, 0,
        "сигнала компакции на свежей строке нет"
    );
}

/// Вторая граница того же контракта (ревью Common-1, фаза 2): тишина
/// глубокая — сталл-проход достигнут, но интервал раунда пингов не
/// вышел, проход завершается до гейта и проба не зовётся. Пин
/// сюрприза ручного прогона #1857: после мягкого пинга сигнал
/// компакции молчит до конца интервала — дизайн из тела, теперь
/// закреплён юнитом.
#[tokio::test]
async fn compaction_probe_skipped_within_round_interval() {
    const NOW: u64 = 100_000_000;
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
        // тишина 25 минут — мягкий гейт пройден, сталл-проход идёт
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        compaction_ms: Mutex::new(Some(NOW - 25 * 60_000)),
        ..FakeSessions::new()
    });

    // пинг раунда 2 минуты назад — интервал (30 мин) не вышел
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![(64, Status::InProgress, NOW - 2 * 60_000)],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board, sess.clone(), state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.compaction_calls.load(Ordering::SeqCst),
        0,
        "интервал раунда не вышел — проход завершается до гейта"
    );
    assert_eq!(
        out.compaction_running, 0,
        "сигнала компакции внутри интервала нет"
    );
}

/// Порядок гейтов на смерженном коде (#1857 + #1823): маркер компакции
/// открыт И молодой джоб стоит — выигрывает компакция-гейт (решение о
/// подавлении — после компакции, uwuwu#3009 срез 3). Комбинация доказана тестом, а не порядком
/// строк в коде.
#[tokio::test]
async fn compaction_gate_wins_over_live_job() {
    const NOW: u64 = 100_000_000;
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
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,

        // маркер компакции открыт + молодой джоб — оба супрессора
        compaction_ms: Mutex::new(Some(NOW - 10 * 60_000)),
        background_busy_age: Some(20 * 60_000),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(
        board,
        sess.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "маркер компакции — сигнал компакции"
    );
    assert_eq!(
        out.live_job_suppressed, 0,
        "гейт джобов не достигнут — двойного подавления нет"
    );
    // uwuwu#3009 срез 3: проба джобов идёт рано (до компакция-гейта) и
    // пишет запись; решение о подавлении по-прежнему после компакции —
    // двойного подавления нет (live_job_suppressed выше).
    assert_eq!(
        sess.jobs_calls.load(Ordering::SeqCst),
        1,
        "ранняя проба джобов зовётся один раз до компакция-гейта"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации нет");
    assert_eq!(out.stall_pings, 0, "коммент-пинга нет");
    assert_eq!(out.soft_pings, 0, "мягкого пинга нет");
}

/// Маркер исчез (компакция завершилась) — старая механика возвращается:
/// мягкий пинг уходит idle-сессии, гейт не держит строку вечно.
#[tokio::test]
async fn compaction_gate_releases_when_marker_clears() {
    const NOW: u64 = 100_000_000;
    let (board, _state, sessions, _u) = compaction_stall_fixture(Some(NOW - 25 * 60_000), None);
    let held = quota_stall_usecase(
        board.clone(),
        sessions.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = held.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "маркер на месте — строка держится"
    );
    assert_eq!(out.soft_pings, 0, "пингов на компакции нет");
    *sessions.compaction_ms.lock().unwrap() = None;
    let released = quota_stall_usecase(
        board.clone(),
        sessions.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = released.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 0,
        "маркера нет — компакция-класс не применяется"
    );
    assert_eq!(
        out.soft_pings, 1,
        "механика вернулась: мягкий пинг idle-сессии после компакции"
    );
}

//! Подавление сталла живыми фоновыми джобами (#1823).

use super::*;

/// Живой молодой джоб подавляет сталл (#1823): тишина при завершённом
/// ходе, раунд исчерпан — без гейта была бы эскалация; running-джоб
/// 20 мин (моложе часа) — ни пингов, ни паркинга, каунтеры раунда
/// не растут (пост-джобный пинг не задержан).
#[tokio::test]
async fn live_job_suppresses_stall_no_pings_no_escalation() {
    let (board, state, u) = jobs_stall_fixture(Some(20 * 60_000), false);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 1, "подавление видно в outcome");
    assert_eq!(out.stall_flagged, 0, "эскалации нет");
    assert_eq!(out.stall_pings, 0, "коммент-пинга нет");
    assert_eq!(out.soft_pings, 0, "мягкого пинга нет");
    assert_eq!(
        state.0.lock().unwrap().stalls.len(),
        2,
        "каунтеры раунда не растут — пост-джобный пинг не задержан"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется: живой джоб = живая сессия"
    );
}

/// Джоб старше горизонта — прежняя механика (#1823, страховка ADR-044):
/// running 61 мин при исчерпанном раунде — эскалация как раньше.
#[tokio::test]
async fn old_job_escalates_as_before() {
    let (board, _state, u) = jobs_stall_fixture(Some(61 * 60_000), false);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 0, "подавления нет");
    assert_eq!(
        out.stall_flagged, 1,
        "старый джоб — прежняя механика, эскалация"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "парковка старого джоба — как обычный сталл"
    );
}

/// Граница горизонта строгая: возраст ровно час — уже не «моложе»,
/// подавления нет, мягкий пинг уходит (свежий раунд, тишина 25 мин idle).
#[tokio::test]
async fn horizon_boundary_is_strict() {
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
        background_busy_age: Some(crate::runtime_values::stall_job_horizon_ms()),
        jobs_err_sessions: Mutex::default(),
        ..FakeSessions::new()
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = quota_stall_usecase(board.clone(), sess, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 0, "ровно час — не моложе");
    assert_eq!(out.soft_pings, 1, "пинг уходит по старой механике");
}

/// Err пробы — прежняя механика (#1823): отказ вспомогательной пробы
/// не парализует эскалацию (прецедент quota_gate).
#[tokio::test]
async fn jobs_probe_err_keeps_old_mechanics() {
    let (_board, _state, u) = jobs_stall_fixture(None, true);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 0, "Err пробы — подавления нет");
    assert_eq!(
        out.stall_flagged, 1,
        "эскалация живёт при недоступной пробе джобов"
    );
}

/// Различающая сила (#1823, форма среза 3 uwuwu#3009): джоб
/// завершился — подавление по живой пробе снялось; память последнего
/// джоба держит пропуск (`live_job_recent`), а после окна памяти
/// детектор срабатывает штатно (мягкий пинг).
#[tokio::test]
async fn suppression_releases_when_job_ends_and_memory_expires() {
    const T0: u64 = 100_000_000;
    let now = Arc::new(Mutex::new(T0));
    let state = Arc::new(MemState(Mutex::default()));
    let board = dev_board_64();
    let sess_with_job = |job_age: Option<u64>| {
        Arc::new(FakeSessions {
            activity_ms: Some(T0 - 25 * 60_000),
            idle_reply: true,
            background_busy_age: job_age,
            jobs_err_sessions: Mutex::default(),
            ..FakeSessions::new()
        })
    };

    // тик 1: молодой джоб — подавление прежней веткой, запись пишется
    let u = jobs_rig(
        board.clone(),
        sess_with_job(Some(20 * 60_000)),
        state.clone(),
        now.clone(),
        T0 - 50 * 60_000,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 1, "тик 1: живой джоб подавлен");
    assert_eq!(out.live_job_recent, 0, "тик 1: память ещё не нужна");
    assert_eq!(out.soft_pings, 0, "тик 1: пинга нет");
    assert_eq!(
        state.live_job_seen("B", 64),
        Some(("ses_dev_64".to_string(), T0)),
        "тик 1: запись последнего живого джоба"
    );

    // тик 2 (+16 мин, джобов нет): память истекла по мягкому порогу —
    // тишина от записи 16 мин, детектор срабатывает штатно
    *now.lock().unwrap() = T0 + 16 * 60_000;
    let u2 = jobs_rig(
        board.clone(),
        sess_with_job(None),
        state.clone(),
        now.clone(),
        T0 - 50 * 60_000,
    );
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.live_job_suppressed, 0, "тик 2: подавлять нечего");
    assert_eq!(
        out2.live_job_recent, 0,
        "тик 2: память короче порога не держит"
    );
    assert_eq!(out2.soft_pings, 1, "тик 2: детектор сработал штатно");
}

/// Траектория за горизонтом — тестом (#1823, ревью круг 2): старый
/// джоб не глушит контур — мягкий пинг #1 на свежем раунде, а при
/// исчерпанном раунде эскалация (пинг #2 → Needs attention — путь
/// старой механики, покрыт существующими сталл-тестами).
#[tokio::test]
async fn old_job_trajectory_ping_then_escalation() {
    const NOW: u64 = 100_000_000;

    // шаг 1: свежий раунд + старый джоб — мягкий пинг #1, метка пишется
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
        background_busy_age: Some(61 * 60_000),
        jobs_err_sessions: Mutex::default(),
        ..FakeSessions::new()
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = quota_stall_usecase(board, sess, state.clone(), None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 0, "старый джоб не подавляет");
    assert_eq!(out.soft_pings, 1, "шаг 1: мягкий пинг #1 уходит");
    assert_eq!(
        state.0.lock().unwrap().stalls.len(),
        1,
        "шаг 1: метка раунда пишется"
    );

    // шаг 2: исчерпанный раунд + старый джоб — эскалация, не тишина
    let (board2, _state2, u2) = jobs_stall_fixture(Some(61 * 60_000), false);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out2.stall_flagged, 1,
        "шаг 2: парковка при живом старом джобе"
    );
    assert!(
        board2
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "шаг 2: строка в Needs attention"
    );
}

/// Срез 2 (uwuwu#3009): раунд считается от входа в статус, не от его
/// имени. Исчерпанный раунд (2 пинга), парковка, возврат владельца в тот
/// же статус: метка последнего пинга старше входа в статус — счётчик
/// с нуля, уходит мягкий пинг №1, строка не паркуется повторно.
#[tokio::test]
async fn round_restarts_when_ping_older_than_status_entry() {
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
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        ..FakeSessions::new()
    });
    // два пинга 50/40 мин назад; вход в статус 30 мин назад (после пингов);
    // активность 25 мин назад — ход держателя в новом раунде был
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 50 * 60_000),
            (64, Status::InProgress, NOW - 40 * 60_000),
        ],
        status_entries: vec![(64, NOW - 30 * 60_000)],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board.clone(), sess, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 1, "новый раунд: мягкий пинг №1");
    assert_eq!(out.stall_flagged, 0, "повторной парковки нет");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка остаётся на стадии"
    );
}

/// Срез 3 (uwuwu#3009), переворот пина цены #1823: свежая строка
/// (тишина ниже мягкого порога) пробу дёргает один раз — подавляющая
/// проба пишет запись «последний живой джоб», подавления нет (до
/// гейта проход не доходит). Лишний HTTP-зов на строку каждый тик —
/// принятая цена среза 3 (см. план, «Контракт среза 3», «Цена»).
#[tokio::test]
async fn jobs_probe_runs_below_soft_gate_and_writes_record() {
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

        // молодой джоб стоит: запись пишется уже на свежей строке
        background_busy_age: Some(4 * 60_000),
        ..FakeSessions::new()
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = quota_stall_usecase(board, sess.clone(), state.clone(), None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.jobs_calls.load(Ordering::SeqCst),
        1,
        "один вызов пробы за проход (кэш в проходе)"
    );
    assert_eq!(
        state.live_job_seen("B", 64),
        Some(("ses_dev_64".to_string(), NOW)),
        "подавляющая проба ниже порога пишет запись"
    );
    assert_eq!(
        out.live_job_suppressed, 0,
        "подавления на свежей строке нет — гейт ниже порога не достигается"
    );
    assert_eq!(out.soft_pings, 0, "пинга на свежей строке нет");
}

/// Срез 3 (uwuwu#3009), переворот пина интервала #1823: тишина
/// глубокая, интервал раунда пингов не вышел — проба всё равно зовётся
/// один раз и обновляет запись; счётчик раунда не растёт, пинга в
/// интервале нет.
#[tokio::test]
async fn jobs_probe_runs_within_round_interval_and_writes_record() {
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
        background_busy_age: Some(20 * 60_000),
        ..FakeSessions::new()
    });

    // пинг раунда 2 минуты назад — интервал (30 мин) не вышел
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![(64, Status::InProgress, NOW - 2 * 60_000)],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board, sess.clone(), state.clone(), None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.jobs_calls.load(Ordering::SeqCst),
        1,
        "проба зовётся один раз до интервала раунда"
    );
    assert_eq!(
        state.live_job_seen("B", 64),
        Some(("ses_dev_64".to_string(), NOW)),
        "запись обновлена внутри интервала"
    );
    let (_, _, count) = state.stall_ping("B", 64).expect("раунд жив");
    assert_eq!(count, 1, "счётчик раунда внутри интервала не растёт");
    assert_eq!(
        out.live_job_suppressed, 0,
        "подавления внутри интервала нет"
    );
    assert_eq!(out.soft_pings, 0, "пинга внутри интервала нет");
}

/// Подвижные часы траекторий среза 3 (uwuwu#3009): now задаёт тест.
struct MovableClock(Arc<Mutex<u64>>);
impl Clock for MovableClock {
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

fn dev_board_64() -> Arc<FakeBoard> {
    Arc::new(FakeBoard {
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
    })
}

fn jobs_rig(
    board: Arc<FakeBoard>,
    sess: Arc<FakeSessions>,
    state: Arc<MemState>,
    now: Arc<Mutex<u64>>,
    boot_ms: u64,
) -> TickUseCase {
    TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sess)),
        clock: Arc::new(MovableClock(now)),
        state,
        boot_ms,
        ..base_usecase()
    }
}

/// Срез 3, короткий джоб до порога (форма инстансов постановки):
/// тик 1 — тишина 3 мин, джоб 1 мин: только запись. Тик 2 (+12 мин) —
/// джобов нет, тишина от активности 15 мин, от записи 12 мин:
/// пропуск по памяти, пинга нет.
#[tokio::test]
async fn short_job_before_soft_gate_memory_skips_next_tick() {
    const T0: u64 = 100_000_000;
    let now = Arc::new(Mutex::new(T0));
    let state = Arc::new(MemState(Mutex::default()));
    let board = dev_board_64();
    let sess_with_job = |job_age: Option<u64>| {
        Arc::new(FakeSessions {
            activity_ms: Some(T0 - 3 * 60_000),
            idle_reply: true,
            background_busy_age: job_age,
            jobs_err_sessions: Mutex::default(),
            ..FakeSessions::new()
        })
    };

    let u = jobs_rig(
        board.clone(),
        sess_with_job(Some(60_000)),
        state.clone(),
        now.clone(),
        T0,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 0, "тик 1: тишина ниже порога");
    assert_eq!(out.live_job_suppressed, 0, "тик 1: гейт не достигнут");
    assert_eq!(
        state.live_job_seen("B", 64),
        Some(("ses_dev_64".to_string(), T0)),
        "тик 1: короткая проба до порога пишет запись"
    );

    *now.lock().unwrap() = T0 + 12 * 60_000;
    let sess2 = sess_with_job(None);
    let u2 = jobs_rig(board, sess2.clone(), state, now, T0);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess2.jobs_calls.load(Ordering::SeqCst),
        1,
        "тик 2: проба одна за проход"
    );
    assert_eq!(out2.live_job_recent, 1, "тик 2: пропуск по памяти джоба");
    assert_eq!(out2.soft_pings, 0, "тик 2: пинга нет");
    assert_eq!(out2.stall_flagged, 0, "тик 2: парковки нет");
}

/// Срез 3, длинный джоб через порог: тик 1 — тишина 25 мин, джоб 5 мин:
/// подавление прежней веткой + запись. Тик 2 (+10 мин) — джобов нет:
/// пропуск по памяти.
#[tokio::test]
async fn long_job_through_gate_then_memory_skips() {
    const T0: u64 = 100_000_000;
    let now = Arc::new(Mutex::new(T0));
    let state = Arc::new(MemState(Mutex::default()));
    let board = dev_board_64();
    let sess_with_job = |job_age: Option<u64>| {
        Arc::new(FakeSessions {
            activity_ms: Some(T0 - 25 * 60_000),
            idle_reply: true,
            background_busy_age: job_age,
            jobs_err_sessions: Mutex::default(),
            ..FakeSessions::new()
        })
    };

    let u = jobs_rig(
        board.clone(),
        sess_with_job(Some(5 * 60_000)),
        state.clone(),
        now.clone(),
        T0 - 50 * 60_000,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.live_job_suppressed, 1,
        "тик 1: прежняя ветка подавления"
    );
    assert_eq!(
        state.live_job_seen("B", 64),
        Some(("ses_dev_64".to_string(), T0)),
        "тик 1: запись"
    );

    *now.lock().unwrap() = T0 + 10 * 60_000;
    let u2 = jobs_rig(board, sess_with_job(None), state, now, T0 - 50 * 60_000);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.live_job_recent, 1, "тик 2: пропуск по памяти");
    assert_eq!(out2.soft_pings, 0, "тик 2: пинга нет");
}

/// Срез 3, граница памяти: тишина от записи достигла мягкого порога —
/// уходит мягкий пинг №1, память детект бессрочно не отключает.
#[tokio::test]
async fn memory_expires_at_soft_gate_ping_fires() {
    const T0: u64 = 100_000_000;
    let now = Arc::new(Mutex::new(T0));
    let state = Arc::new(MemState(Mutex::default()));
    let board = dev_board_64();
    let sess_with_job = |job_age: Option<u64>| {
        Arc::new(FakeSessions {
            activity_ms: Some(T0 - 25 * 60_000),
            idle_reply: true,
            background_busy_age: job_age,
            jobs_err_sessions: Mutex::default(),
            ..FakeSessions::new()
        })
    };

    let u = jobs_rig(
        board.clone(),
        sess_with_job(Some(5 * 60_000)),
        state.clone(),
        now.clone(),
        T0 - 50 * 60_000,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 1, "тик 1: подавление");

    *now.lock().unwrap() = T0 + 20 * 60_000;
    let u2 = jobs_rig(board, sess_with_job(None), state, now, T0 - 50 * 60_000);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.live_job_recent, 0, "память истекла");
    assert_eq!(out2.soft_pings, 1, "мягкий пинг №1 по старой механике");
}

/// Срез 3, ошибка пробы при живой записи: Err запись не применяет —
/// пинг прежней механикой (пин правила uwuwu#1823).
#[tokio::test]
async fn jobs_probe_err_does_not_apply_memory() {
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        live_job_seen: vec![(64, "ses_dev_64".to_string(), NOW - 2 * 60_000)],
        ..Default::default()
    })));
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        jobs_err_sessions: Mutex::new(vec!["ses_dev_64".to_string()]),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(dev_board_64(), sess, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_recent, 0, "Err не применяет память");
    assert_eq!(out.live_job_suppressed, 0, "Err не подавляет");
    assert_eq!(out.soft_pings, 1, "пинг прежней механикой");
}

/// Срез 3, чужая сессия: запись под другой сессией к текущему
/// держателю не применяется.
#[tokio::test]
async fn foreign_session_record_not_applied() {
    const NOW: u64 = 100_000_000;
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        live_job_seen: vec![(64, "ses_other".to_string(), NOW - 2 * 60_000)],
        ..Default::default()
    })));
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(dev_board_64(), sess, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_recent, 0, "чужая запись не применяется");
    assert_eq!(out.soft_pings, 1, "пинг прежней механикой");
}

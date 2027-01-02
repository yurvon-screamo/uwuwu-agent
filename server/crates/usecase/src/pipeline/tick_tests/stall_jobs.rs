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

/// Различающая сила (#1823): джоб завершился — подавление снялось,
/// детектор срабатывает штатно (мягкий пинг на свежем раунде).
#[tokio::test]
async fn suppression_releases_when_job_ends() {
    const NOW: u64 = 100_000_000;
    fn board_with_dev() -> Arc<FakeBoard> {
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
    fn sess_with_job(job_age: Option<u64>) -> Arc<FakeSessions> {
        Arc::new(FakeSessions {
            activity_ms: Some(NOW - 25 * 60_000),
            idle_reply: true,
            background_busy_age: job_age,
            jobs_err_sessions: Mutex::default(),
            ..FakeSessions::new()
        })
    }

    // тик 1: молодой джоб — подавление, каунтеры раунда не пишутся
    let state = Arc::new(MemState(Mutex::default()));
    let board = board_with_dev();
    let u = quota_stall_usecase(
        board.clone(),
        sess_with_job(Some(20 * 60_000)),
        state.clone(),
        None,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.live_job_suppressed, 1, "тик 1: живой джоб подавлен");
    assert_eq!(out.soft_pings, 0, "тик 1: пинга нет");
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "тик 1: метка раунда не пишется"
    );

    // тик 2: джоб завершился — тот же state, метки нет, мягкий пинг уходит
    let board2 = board_with_dev();
    let u2 = quota_stall_usecase(board2.clone(), sess_with_job(None), state.clone(), None);
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.live_job_suppressed, 0, "тик 2: подавлять нечего");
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

/// Пин вызова пробы (#1823, ревью Common-1): свежая строка (тишина ниже
/// гейтов) не дёргает пробу вовсе — даже при стоящем молодом джобе.
/// Гейт, поднятый выше порогов тишины, красит тестом: лишний HTTP-зов
/// на каждую строку каждый тик (прецеденты limit/quota, compaction).
#[tokio::test]
async fn jobs_probe_skipped_while_silence_below_gate() {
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

        // молодой джоб стоит: лишний вызов пробы виден даже на свежей строке
        background_busy_age: Some(4 * 60_000),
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
        sess.jobs_calls.load(Ordering::SeqCst),
        0,
        "свежая строка не доходит до сталл-решения — проба джобов не зовётся"
    );
    assert_eq!(
        out.live_job_suppressed, 0,
        "подавления на свежей строке нет"
    );
}

/// Вторая граница того же контракта: тишина глубокая, но интервал
/// раунда пингов не вышел — сталл-проход завершается до гейта, проба
/// не зовётся (прецедент compaction_probe_skipped_within_round_interval).
#[tokio::test]
async fn jobs_probe_skipped_within_round_interval() {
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
    let u = quota_stall_usecase(board, sess.clone(), state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.jobs_calls.load(Ordering::SeqCst),
        0,
        "интервал раунда не вышел — проход завершается до гейта"
    );
    assert_eq!(
        out.live_job_suppressed, 0,
        "подавления внутри интервала нет"
    );
}

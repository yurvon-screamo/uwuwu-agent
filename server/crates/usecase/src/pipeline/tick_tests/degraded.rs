//! Деградации проб: сталл, аналитик, преемпшн.

use super::*;

/// Полоса отказов пробы достигает порога деградации (#1281): пять слепых
/// строк — probe_failed на уровне crate::runtime_values::probe_degrade_min_rows(), run() сигнализирует
/// деградацию одним громким событием stall.probe_degraded; эскалаций и
/// пингов по недостоверным вердиктам нет.
#[tokio::test]
async fn probe_degradation_strip_reaches_threshold_signal() {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    let mut rows = Vec::new();
    for n in 71..76u64 {
        rows.push(dev_task(n, &format!("ses_dev_{n}")));
    }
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
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_fails_sessions: Mutex::new(vec![
            "ses_dev_71".into(),
            "ses_dev_72".into(),
            "ses_dev_73".into(),
            "ses_dev_74".into(),
            "ses_dev_75".into(),
        ]),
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
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock: Arc::new(BigClock),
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
        out.probe_failed,
        crate::runtime_values::probe_degrade_min_rows(),
        "полоса отказов = порогу деградации: громкое событие stall.probe_degraded"
    );
    assert_eq!(out.stall_flagged, 0, "эскалаций по слепым пробам нет");
    assert_eq!(out.soft_pings, 0);
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "деградация пробы не паркует строки"
    );
}

#[tokio::test]
async fn analyst_wave_degrades_on_partial_outage() {
    // Смешанное здоровье (ревью #1450): один исполнитель отказной, живой
    // отвечает — волна идёт; живой union читает alive-гвард (#2112: путь
    // волны больше не считает busy). Бывший strict-скан падал Err на любом
    // отказе и ставил волну.
    let state = Arc::new(MemState(Mutex::default()));
    let live = Arc::new(FakeSessions::new());
    let mut failing = FakeSessions::new();
    failing.list_fails = true;
    let failing = Arc::new(failing);
    let (mut u, _) = analyst_uc_with_cup(
        vec![titled(302, "заявка на разбор", Status::Analys)],
        state,
        live.clone(),
        7,
    );
    u.sessions = Arc::new(SessionRouter::new(
        "node-a",
        live.clone(),
        vec![("node-b".into(), failing)],
        std::collections::HashMap::new(),
    ));
    let spawned = u
        .tick()
        .await
        .expect("частичный отказ — не Err, деградация по исполнителю");
    assert_eq!(
        spawned, 1,
        "волна идёт при частичном отказе — alive-гвард по живому union"
    );
    assert_eq!(
        live.specs.lock().unwrap().len(),
        1,
        "спавн ушёл живому исполнителю"
    );
}

#[tokio::test]
async fn cup_preempt_clear_session_failure_degrades_to_respawn() {
    // Краш-окно: гашение исполнителя удалось, запись на доску (снятие
    // ячейки) упала → гашение засчитано, строка остаётся с мёртвым id
    // и деградирует к прежнему поведению: dead-ветка → respawn с
    // луп-гвардом (не хуже status quo).
    let victim = row_with_session(1, "ses_a", Priority::Low);
    let mut waiter = task(2, Status::InProgress);
    waiter.set_priority(Priority::Medium);
    let (u, board, sessions, _) = usecase(vec![victim, waiter], PrState::Missing);
    board.clear_session_fails.store(true, Ordering::Relaxed);
    live_busy(&sessions, "ses_a");
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(out.preempts, 1, "гашение засчитано — слот освобождён");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l == "clear#1=Dev"),
            "снятие ячейки не удалось — путь деградации"
        );
    }

    // строка осталась с мёртвым id → следующий свободный тик забирает
    // её dead-веткой (respawn с луп-гвардом), как до фикса
    busy_exactly(&sessions, &[]);
    mark_dead(&sessions, "ses_a");
    sessions.live.lock().unwrap().retain(|s| s.id != "ses_a");
    let out2 = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        out2.spawns_done, 1,
        "мёртвая ячейка обслужена respawn'ом — прежняя механика"
    );
}

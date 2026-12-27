//! Лимитный гейт сталла: окно подписки исчерпано (#1477).

use super::*;

/// Лимитный гейт (#1477): окно исчерпано — тишина классифицирована как
/// лимитная: ни пингов, ни эскалации, ни записи каунтеров раунда.
#[tokio::test]
async fn limit_exhaustion_holds_row_without_pings_escalation_or_counters() {
    let (board, state, u) =
        quota_stall_fixture(Some(Arc::new(FakeQuota::new(FakeQuotaState::Exhausted))));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.limit_paused, 1, "лимитная пауза видна в outcome");
    assert_eq!(out.stall_flagged, 0, "эскалации по лимитной тишине нет");
    assert_eq!(out.stall_pings, 0, "коммент-пинг на паузе не отправляется");
    assert_eq!(out.soft_pings, 0, "мягкий пинг на паузе не отправляется");
    assert_eq!(
        state.0.lock().unwrap().stalls.len(),
        2,
        "каунтеры раунда не растут — пост-резетный пинг не задержан"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется: лимитная тишина не сбой сессии"
    );
}

/// Срез F (#2271, инцидент #2244): квота zai исчерпана, а модель этапа
/// строки — синтетический провайдер фикстуры моделей. Гейт чужого провайдера не
/// ставит паузу, пробу не вызывает — а строка получает обычный мягкий
/// пинг (сценарий BDD тела: «мягкий пинг уходит»).
#[tokio::test]
async fn quota_of_other_provider_never_pauses_the_row() {
    const NOW: u64 = 100_000_000;
    let quota = Arc::new(FakeQuota::with_provider(
        FakeQuotaState::Exhausted,
        "zai-coding-plan",
    ));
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
        ..FakeSessions::new()
    });
    let state = Arc::new(MemState(Mutex::default()));
    let u = quota_stall_usecase(board, sess.clone(), state, Some(quota.clone()));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.limit_paused, 0,
        "чужая квота не паузит строку синтетического фикстура"
    );
    assert_eq!(
        quota.calls.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "проба чужого провайдера не вызывается вовсе (#2244: 34 тика)"
    );
    assert_eq!(out.soft_pings, 1, "после пропуска гейта уходит мягкий пинг");
    let prompts = sess.prompts.lock().unwrap();
    assert!(
        prompts.iter().any(|p| p.contains("Soft ping")),
        "записанный промпт — мягкий сталл-пинг в сессию строки: {prompts:?}"
    );
}

/// Срез F: квота провайдера модели этапа — пауза как раньше.
#[tokio::test]
async fn quota_of_stage_provider_pauses_the_row() {
    // Провайдер этапа — провайдер синтетического фикстура моделей (static).
    let quota = Arc::new(FakeQuota::with_provider(FakeQuotaState::Exhausted, "test"));
    let (_board, _state, u) = quota_stall_fixture(Some(quota.clone()));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.limit_paused, 1, "своя квота паузит строку");
    assert!(
        quota.calls.load(std::sync::atomic::Ordering::Relaxed) >= 1,
        "проба своей квоты вызывается"
    );
}

/// Окно живо (проба ok) — старая механика без изменений: раунд
/// исчерпан, эскалация как раньше.
#[tokio::test]
async fn quota_probe_ok_keeps_old_mechanics() {
    let (board, _state, u) =
        quota_stall_fixture(Some(Arc::new(FakeQuota::new(FakeQuotaState::Ok))));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.limit_paused, 0, "исчерпания нет — паузы нет");
    assert_eq!(
        out.stall_flagged, 1,
        "раунд исчерпан, сессия жива — эскалация по старой механике"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "парковка обычного сталла не заблокирована гейтом"
    );
}

/// Err пробы квоты — старая механика немедленно: отказ вспомогательной
/// пробы не парализует эскалацию сталл-детекта.
#[tokio::test]
async fn quota_probe_err_keeps_old_mechanics() {
    let (_board, _state, u) =
        quota_stall_fixture(Some(Arc::new(FakeQuota::new(FakeQuotaState::Err))));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.limit_paused, 0, "Err пробы — паузы нет");
    assert_eq!(
        out.stall_flagged, 1,
        "эскалация живёт при недоступной пробе квоты"
    );
}

/// Самовозобновление (#1477): спад процента между тиками — строка снимает
/// паузу и получает обычный мягкий пинг (idle-ход завершён без транзакции).
/// Гейт не пишет каунтеры — пост-резетный (пост-спадный) пинг не задержан.
#[tokio::test]
async fn limit_pause_releases_when_window_drains() {
    let quota = Arc::new(FakeQuota::new(FakeQuotaState::Exhausted));
    let (_board, state, u) = quota_stall_fixture(Some(quota.clone()));

    // чистый state: раунд пингов не начат — пауза держит строку ДО первого
    // пинга, а не после исчерпания раунда
    state.0.lock().unwrap().stalls.clear();
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.limit_paused, 1,
        "первый тик: окно исчерпано — строка на паузе"
    );
    assert_eq!(
        out.soft_pings, 0,
        "пауза до пинга: мягкий пинг не сжигается в лимитном окне"
    );
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "пауза не пишет каунтеры — раунд не начат"
    );
    *quota.state.lock().unwrap() = FakeQuotaState::Ok;
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.limit_paused, 0, "спад процента — пауза не продлевается");
    assert_eq!(
        out.soft_pings, 1,
        "самовозобновление: обычный мягкий пинг после спада"
    );
}

/// Проба квоты — только на сталл-решении (#1477, ревью L3): свежая
/// строка (тишина ниже гейтов) не дёргает пробу вовсе.
#[tokio::test]
async fn limit_probe_runs_only_at_stall_decision() {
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
        // активность 5 минут назад (300_000 ms) — ниже мягкого гейта тишины
        activity_ms: Some(NOW - 5 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    });
    let quota = Arc::new(FakeQuota::new(FakeQuotaState::Ok));
    let u = quota_stall_usecase(
        board,
        sess,
        Arc::new(MemState(Mutex::default())),
        Some(quota.clone()),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        quota.calls.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "свежая строка не доходит до сталл-решения — проба не зовётся"
    );
    assert_eq!(out.limit_paused, 0);
}

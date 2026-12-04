//! Компакт-проход аналитика и ревьювера: пины событий.
//!
//! Сцены перенесены из tick_tests.rs без правок (#1864).

use super::*;

#[tokio::test]
async fn analyst_review_held_when_cup_full() {
    // Ревью-волна аналитики подчинена единому капу, как спавн стадии.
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
    assert_eq!(spawned, 0, "ревью-волна при полном капе не спавнится");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_compact_fires_on_idle_full_session_1607() {
    // Проход (#1607, срез 4): idle-сессия с занятостью выше доли —
    // нативная адмиссия, метка ДО POST (ADR-082).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0); // тишина = всё время тика
    fake.usage.lock().unwrap().insert("ses_master".into(), 70.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 70.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "адмиссия в привязанную сессию"
    );
    assert!(
        state.master_compact_ms("analyst", "p") == 20_000_000,
        "метка коулдауна выставлена"
    );
}

#[tokio::test]
async fn analyst_compact_skips_fresh_session_1607() {
    // Свежая сессия (idle ниже порога) — проход молчит, метки нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(20_000_000); // idle 0
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "свежая сессия — адмиссии нет"
    );
    assert!(
        state.master_compact_ms("analyst", "p") == 0,
        "метка не выставлена"
    );
}

#[tokio::test]
async fn analyst_compact_honours_cooldown_1607() {
    // Коулдаун прошлой адмиссии — повторного выстрела нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    state.set_master_compact_ms("analyst", "p", 20_000_000 - 60_000); // минута назад
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "коулдаун держит повторную адмиссию"
    );
}

#[tokio::test]
async fn analyst_compact_held_when_cup_full_1607() {
    // CUP полон на старте тика — проход откладывается целиком без метки
    // (бот-ветка вне гейта — UC-05: «Ботов не гейти»; гейт только здесь,
    // Low-6 р.4). Занятой слот держит чужая сессия (роль не analyst —
    // alive-скип волны не срабатывает, волн в доске нет).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        1, // кап занят чужой сессией
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "при полном капе адмиссии нет"
    );
    assert_eq!(
        state.master_compact_ms("analyst", "p"),
        0,
        "отложка метку не ставит — ретрай следующим тиком"
    );
}

#[tokio::test]
async fn analyst_compact_off_without_section_1607() {
    // Секции [compact] нет — проход off: idle-полная сессия не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(state, sessions.clone(), Arc::new(LostClock), None, 7);
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "без секции — no-op"
    );
}

#[tokio::test]
async fn analyst_compact_ignores_foreign_role_bindings_1607() {
    // Форма «роль:проект» (#1634): проход мастер-сессий аналитика не
    // трогает привязки других ролей (префиксный матч lapнул бы
    // analyst-reviewer:* — проект был бы неверен).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_reviewer",
        &smart_raw(),
        "/tmp/checkout",
    );
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state,
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "проход тронул только свою роль"
    );
}

#[tokio::test]
async fn analyst_compact_probe_failure_aborts_whole_pass_1607() {
    // #1607 (тестер-пин): отказ пробы активности по живой привязке —
    // достоверности тишины нет (#1281), проход завершается ЦЕЛИКОМ,
    // а не молча пропускает строку: остальные проекты не адмиссились
    // на этом тике (эталон — бот-супервизор, Unknown ≠ Dead).
    let state = Arc::new(MemState(Mutex::default()));
    // проекты в порядке прохода (sorted): первый — с отказывающей пробой
    state.set_master_binding(
        "analyst",
        "pa",
        "ses_probe_err",
        &flash_raw(),
        "/tmp/checkout",
    );
    state.set_master_binding(
        "analyst",
        "pb",
        "ses_pb_idle",
        &flash_raw(),
        "/tmp/checkout",
    );
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0); // idle достаточен — но проба pa врёт отказом
    fake.activity_fails_sessions
        .lock()
        .unwrap()
        .push("ses_probe_err".into());
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_pb_idle".into(), 90.0);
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
        }),
        boards: vec![
            AnalystBoard {
                project: "pb".into(),
                board: "B2".into(),
                checkout: "/tmp/checkout".into(),
            },
            AnalystBoard {
                project: "pa".into(),
                board: "B".into(),
                checkout: "/tmp/checkout".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(LostClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: Some(compact_policy_1607()),
    };
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "отказ пробы — адмиссий нет (проход завершён)"
    );
    assert!(
        state.master_compact_ms("analyst", "pa") == 0
            && state.master_compact_ms("analyst", "pb") == 0,
        "метки не выставлены — ретрай следующим тиком без коулдауна"
    );
}

#[tokio::test]
async fn analyst_compact_skips_dead_binding_1661() {
    // Dead-привязка аналитика компактом не трогается (парность с #1634).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_old", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.dead_sessions.lock().unwrap().push("ses_old".into());
    fake.usage.lock().unwrap().insert("ses_old".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "мёртвая привязка пропущена"
    );
    assert_eq!(state.master_compact_ms("analyst", "p"), 0, "метки нет");
}

#[tokio::test]
async fn analyst_compact_skips_unknown_binding_1661() {
    // Unknown-привязка аналитика не даёт ложной тишины: компакта нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_unknown", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.liveness_unknown = true;
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_unknown".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "недостоверная привязка пропущена"
    );
    assert_eq!(state.master_compact_ms("analyst", "p"), 0, "метки нет");
}

//! Дример-волна: привязки и cleaned-хвосты.
//!
//! Сцены перенесены из tick_tests.rs без правок (#1864).

use super::*;

#[tokio::test]
async fn dreamer_held_when_cup_full() {
    // Дример-спавн — тоже запуск хода: при полном капе откладывается.
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            100_000_000
        }
    }
    let sessions = Arc::new(FakeSessions::new());
    // готовая цель дримера (финал, токены, idle > 30 мин) + чужой ход
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_target",
        "developer",
        "succeeded",
        500,
        false,
    ));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: 100_000_000 - 31 * 60_000,
            ..fake_session("ses_stage", "developer", "", 0, true)
        });
    let u = DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(MemState(Mutex::default())),
        clock: Arc::new(BigClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        checkout: "/tmp/checkout".into(),
        cup: 1,
    };
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "дример-спавн при полном капе отложен");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_revival_of_dreamed_session_reprompts() {
    // #1306: отдрименная сессия получила новые сообщения (revival → финал
    // хода → idle ≥ 30 мин) — дример обязан дообработать дополнение
    // повторным прогоном (ADR-005: инвариант 1:1, wakeup-модель).
    let state = Arc::new(MemState(Mutex::default()));
    // Дрим в T1; revival — активность T2 > T1 (дополнение после дрима).
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_target", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(state, sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "revival отдрименной сессии — повторный прогон");
}

// ---- revival/wakeup контур (#1306, инвариант 1:1 — ADR-005) ----

#[tokio::test]
async fn dreamer_repeat_wakes_linked_session_without_new_spawn() {
    // ADR-005 1:1: revival отдрименной сессии — wakeup ТОЙ ЖЕ дример-сессии
    // («повторный прогон»), нового спавна нет; watermark продвигается.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    // живой носитель из реестра линков (дример-агент — вне кандидатов)
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одно дрим-действие за тик");
    assert!(
        prompts[0].starts_with("ses_dream|"),
        "промпт в связанную дример-сессию"
    );
    assert!(
        prompts[0].contains("Repeat run"),
        "wakeup-промпт повторного прогона"
    );
    assert!(
        prompts[0].contains("ses_target"),
        "промпт называет источник"
    );
    drop(prompts);
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "нового спавна нет — инвариант 1:1"
    );
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "watermark продвинут на позицию revival'а"
    );
}

#[tokio::test]
async fn dreamer_without_revival_stays_silent() {
    // Контроль зелёного фона: дрим без последующей активности — тишина.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 31 * 60_000));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0, "без revival дример молчит");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_forever_mark_skips_even_after_activity() {
    // Боты (Forever) — не источники опыта: активность их не реанимирует.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::Forever);
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_first_run_links_created_session() {
    // Первый прогон: спавн + связка «исходная → её дример-сессия».
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1);
    let created = sessions.spawned.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert_eq!(
        state.dreamer_session("ses_target"),
        Some(created[0].clone()),
        "первый прогон связывает носителя с источником"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Post-processing"),
        "новый носитель получает полный промпт пост-обработки"
    );
}

#[tokio::test]
async fn dreamer_repeat_run_counts_into_day_cap() {
    // Повторный прогон — такой же запуск хода: дневной кап его считает.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let day = crate::pipeline::dreamer::jst_day_key(DREAM_NOW);
    for _ in 0..24 {
        state.mark_dreamer_spawn(&day);
    }
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "исчерпанный дневной кап держит и повторный прогон"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_busy_dreamer_blocks_repeat_wakeup() {
    // Живой дример (ход в полёте) блокирует и wakeup-путь — ≤1 живого.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        true,
    ));
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "живой дример — спавна и wakeup нет"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_prune_drops_dead_session_state() {
    // Гигиена: метки/линки сессий вне живого скана сносятся — рост state
    // ограничен живыми сессиями (500-граница легаси ушла, #1306).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_live", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.mark_dreamer("ses_dead", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_live", "ses_l1");
    state.link_dreamer_session("ses_dead", "ses_d1");
    let sessions = Arc::new(FakeSessions::new());
    // живая сессия — сама в скане (кандидат); ses_target/ses_dead вне него
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_live", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(state.clone(), sessions, 7);
    assert_eq!(u.tick().await.unwrap(), 1);
    assert!(
        state.dreamer_mark("ses_dead").is_none(),
        "метка мёртвой сессии снесена"
    );
    assert!(
        state.dreamer_session("ses_dead").is_none(),
        "линк мёртвой сессии снесён"
    );
    assert_eq!(
        state.dreamer_mark("ses_live"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "живая сессия обработана штатно"
    );
}

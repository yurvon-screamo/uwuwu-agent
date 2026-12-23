//! Дример-волна: привязки и cleaned-хвосты.

use super::*;
use crate::pipeline::degraded_list_support::trap_events;

/// Часы с большим now_ms — prune- и горизонт-сценарии (#2320) живут
/// окнами в сутки, малый DREAM_NOW для них не годится.
struct FarNow(u64);
impl Clock for FarNow {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        self.0
    }
}

#[tokio::test]
async fn dreamer_held_when_cup_full() {
    // Дример-спавн — тоже запуск хода: при полном капе откладывается.
    use crate::pipeline::degraded_list_support::has_exact_field;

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
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup: 1,
        peak: PeakWindow::default(),
        tasks: None,
    };
    let (guard, records) = trap_events();
    let spawned = u.tick().await.unwrap();
    drop(guard);
    assert_eq!(spawned, 0, "дример-спавн при полном капе отложен");
    assert!(sessions.spawned.lock().unwrap().is_empty());
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.held_cup"),
        "CUP-гвард остался единственным агрегатным барьером: {records:?}"
    );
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
async fn dreamer_spawns_past_old_daily_threshold() {
    // NFT-1: дневной кап снят — прогоны за сутки идут как первый,
    // повторные проверки на пределах прежнего порога 24 и 39.
    for prior in [24, 39] {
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
            false,
        ));
        let u = dreamer_uc(state, sessions.clone(), 7);
        let spawned = u.tick().await.unwrap();
        assert_eq!(
            spawned,
            1,
            "прогон №{} за сутки не держится капом",
            prior + 1
        );
        assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn dreamer_busy_dreamer_does_not_block_wakeup() {
    // NFT-2: сессия аудита/живой дример не занимает слот — wakeup идёт,
    // хотя в списке есть busy-дример. Событие alive_skip ушло из кода.
    use crate::pipeline::degraded_list_support::has_exact_field;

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
    let (guard, records) = trap_events();
    let spawned = u.tick().await.unwrap();
    drop(guard);
    assert_eq!(spawned, 1, "живой дример не блокирует пост-обработку");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].starts_with("ses_dream|"), "{prompts:?}");
    drop(prompts);
    let records = records.lock().unwrap();
    assert!(
        !has_exact_field(&records, "event", "dreamer.alive_skip"),
        "alive-гард снят: {records:?}"
    );
}

#[tokio::test]
async fn dreamer_busy_target_is_not_spawned_twice() {
    // #1231 не возвращается: снятие alive-гарда не снимает пер-сессионный
    // busy-предикат — сессия с ходом в полёте не становится кандидатом.
    let sessions = Arc::new(FakeSessions {
        extra: Mutex::new(vec![crate::ports::SessionInfo {
            busy: true,
            ..revived_target()
        }]),
        ..FakeSessions::new()
    });
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0, "busy-сессия не кандидат");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_first_spawn_is_not_blocked_by_legacy_cap_or_live_audit() {
    // NFT-1 + NFT-2 на пути ПЕРВОГО прогона (линка ещё нет): живой
    // дример крон-аудита не мешает спавну носителя (прежний порог
    // 24 за сутки снят — см. dreamer_spawns_past_old_daily_threshold).
    use crate::pipeline::degraded_list_support::has_exact_field;

    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_audit",
        "dreamer",
        "succeeded",
        9_000,
        true, // ход крон-аудита в полёте
    ));
    sessions.extra.lock().unwrap().push(revived_target()); // ses_target без линка

    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let (guard, records) = trap_events();
    let spawned = u.tick().await.unwrap();
    drop(guard);

    assert_eq!(
        spawned, 1,
        "первый прогон не держится капом и живым дримером"
    );
    let created = sessions.spawned.lock().unwrap().clone();
    assert_eq!(created.len(), 1, "носитель создан");
    assert_eq!(
        state.dreamer_session("ses_target"),
        Some(created[0].clone()),
        "реестр 1:1 связывает источник с новым носителем"
    );
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "watermark продвинут по факту прогона"
    );
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.spawned"),
        "спавн виден в логе: {records:?}"
    );
    assert!(
        !has_exact_field(&records, "event", "dreamer.alive_skip"),
        "событие снятого alive-гарда не звучит: {records:?}"
    );
}

#[tokio::test]
async fn dreamer_queue_drains_past_old_threshold_while_audit_dreamer_is_live() {
    // Пользовательский сценарий #2204: пачка уснувших сессий длиннее
    // прежнего порога 24 получает пост-обработку в те же сутки, пока в
    // списке живёт дример крон-аудита. Пик не держит (часы тика вне
    // окна), CUP просторный — других барьеров нет.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    {
        let mut x = sessions.extra.lock().unwrap();
        x.push(fake_session(
            "ses_audit",
            "dreamer",
            "succeeded",
            9_000,
            true,
        ));
        for i in 0..26 {
            x.push(crate::ports::SessionInfo {
                updated_ms: DREAM_NOW - 31 * 60_000,
                ..fake_session(
                    &format!("ses_queued_{i:02}"),
                    "developer",
                    "succeeded",
                    700,
                    false,
                )
            });
        }
    }
    // Носители завершают прогоны финальной строкой шага 10 (#2826) —
    // без неё следующий тик уходит в повтор, а не в кандидата очереди.
    *sessions.assistant_reply.lock().unwrap() = Some(crate::ports::AssistantReply {
        created_ms: DREAM_NOW - 60_000,
        text: "нечего взять".into(),
        finished: true,
        is_latest: true,
        finish: Some("stop".into()),
        model: None,
        error: None,
    });
    let u = dreamer_uc(state, sessions.clone(), 7);
    for i in 0..26 {
        assert_eq!(
            u.tick().await.unwrap(),
            1,
            "тик {} не обработал кандидата",
            i
        );
    }
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        26,
        "очередь из 26 (больше старого капа 24) вытягивается за сутки"
    );
    assert_eq!(u.tick().await.unwrap(), 0, "пустая очередь — тишина");
}

#[tokio::test]
async fn dreamer_prune_retains_fresh_dead_marks_and_drops_stale_and_forever() {
    // #2320: метка сессии вне живого скана сносится только старше
    // горизонта удержания 30 суток; свежая мёртвая удерживается,
    // Forever вне скана сносится сразу; линк идёт за меткой источника.
    // Часы большие: DREAM_NOW мал для окна 30 суток.
    let now = 40 * 24 * 60 * 60_000u64;
    let fresh = now - 40 * 60_000;
    let stale = now - crate::pipeline::dreamer::TASK_DREAM_RETENTION_MS - 1000;
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer_sessions_seeded();
    state.mark_dreamer("ses_live", DreamerMark::UpTo(fresh));
    state.mark_dreamer("ses_fresh_dead", DreamerMark::UpTo(fresh));
    state.mark_dreamer("ses_stale_dead", DreamerMark::UpTo(stale));
    state.mark_dreamer("ses_forever_dead", DreamerMark::Forever);
    state.link_dreamer_session("ses_fresh_dead", "ses_fd");
    state.link_dreamer_session("ses_stale_dead", "ses_sd");
    state.link_dreamer_session("ses_forever_dead", "ses_fd2");
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: now - 31 * 60_000,
            ..fake_session("ses_live", "developer", "succeeded", 700, false)
        });
    let u = DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(FarNow(now)),
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup: 7,
        peak: PeakWindow::default(),
        tasks: None,
    };
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(
        state.dreamer_mark("ses_fresh_dead"),
        Some(DreamerMark::UpTo(fresh)),
        "свежая мёртвая метка удержана горизонтом"
    );
    assert_eq!(
        state.dreamer_session("ses_fresh_dead").as_deref(),
        Some("ses_fd"),
        "линк удержанной метки на месте"
    );
    assert!(
        state.dreamer_mark("ses_stale_dead").is_none(),
        "метка старше горизонта снесена"
    );
    assert!(
        state.dreamer_session("ses_stale_dead").is_none(),
        "линк снесён вместе с меткой источника"
    );
    assert!(
        state.dreamer_mark("ses_forever_dead").is_none(),
        "Forever вне живого скана сносится сразу"
    );
    assert!(
        state.dreamer_session("ses_forever_dead").is_none(),
        "линк Forever-источника снесён вместе с меткой"
    );
    assert_eq!(
        state.dreamer_mark("ses_live"),
        Some(DreamerMark::UpTo(now - 31 * 60_000)),
        "живая сессия обработана штатно"
    );
}

// ---- #2150: ход в полёте и живой фон не кандидаты пост-обработки ----

/// Реальный срез инцидента: `time.updated` протух (37 мин), поэтому
/// исполнитель отдаёт `busy=false`, а в хвосте висит assistant с
/// `finish=tool-calls` — шаг с тулой ещё идёт. Этот маркер и удерживает
/// сессию от дримера, даже когда calculated busy уже погас.
#[tokio::test]
async fn dreamer_skips_session_with_turn_in_flight() {
    let sessions = Arc::new(FakeSessions {
        assistant_reply: Mutex::new(Some(crate::ports::AssistantReply {
            created_ms: DREAM_NOW - 37 * 60_000,
            text: String::new(),
            finished: true,
            is_latest: true,
            finish: Some("tool-calls".into()),
            model: None,
            error: None,
        })),
        ..FakeSessions::new()
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 37 * 60_000,
            ..fake_session("ses_inflight", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0, "ход с тулой — дримера нет");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

/// Оборванный маркер старше горизонта не запирает пост-обработку:
/// зомби-ход не должен держать сессию вечно.
#[tokio::test]
async fn dreamer_takes_session_after_stale_turn_marker() {
    let sessions = Arc::new(FakeSessions {
        assistant_reply: Mutex::new(Some(crate::ports::AssistantReply {
            created_ms: DREAM_NOW - 7 * 60 * 60_000,
            text: String::new(),
            finished: true,
            is_latest: true,
            finish: Some("tool-calls".into()),
            model: None,
            error: None,
        })),
        ..FakeSessions::new()
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_stale_turn", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 1, "старый маркер сессию не держит");
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

/// Свежий промпт поверх старого ответа: возраст хода меряется от
/// `time.updated`, а не от прошлого assistant. Обратный срез с обоими
/// маркерами старше горизонта — сессия берётся. Поле `age_min` события
/// обязано совпадать с меткой, по которой принято решение.
#[tokio::test]
async fn dreamer_uses_prompt_time_for_turn_over_old_reply() {
    use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};

    for (updated, expected) in [
        (DREAM_NOW - 31 * 60_000, 0),
        (DREAM_NOW - 7 * 60 * 60_000, 1),
    ] {
        let sessions = Arc::new(FakeSessions {
            assistant_reply: Mutex::new(Some(crate::ports::AssistantReply {
                created_ms: DREAM_NOW - 7 * 60 * 60_000,
                text: String::new(),
                finished: true,
                is_latest: false,
                finish: Some("tool-calls".into()),
                model: None,
                error: None,
            })),
            ..FakeSessions::new()
        });
        sessions
            .extra
            .lock()
            .unwrap()
            .push(crate::ports::SessionInfo {
                updated_ms: updated,
                ..fake_session("ses_new_prompt", "developer", "succeeded", 700, false)
            });
        let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
        let (guard, records) = trap_events();
        let spawned = u.tick().await.unwrap();
        drop(guard);
        assert_eq!(spawned, expected, "updated={updated}");
        if expected == 0 {
            let records = records.lock().unwrap();
            assert!(
                has_exact_field(&records, "event", "dreamer.turn_in_flight_skip"),
                "{records:?}"
            );
            assert!(
                has_exact_field(&records, "age_min", "31"),
                "возраст от промпта, а не от старого ответа: {records:?}"
            );
        }
    }
}

/// Контроль рабочей ветки предиката: тот же срез (ответ и `time.updated`
/// совпадают), но в хвосте `finish=stop` — ход завершён, дример спавнится.
#[tokio::test]
async fn dreamer_takes_idle_session_after_finished_turn() {
    let sessions = Arc::new(FakeSessions {
        assistant_reply: Mutex::new(Some(crate::ports::AssistantReply {
            created_ms: DREAM_NOW - 31 * 60_000,
            text: String::new(),
            finished: true,
            is_latest: true,
            finish: Some("stop".into()),
            model: None,
            error: None,
        })),
        ..FakeSessions::new()
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_idle", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 1, "обычный сон берётся как раньше");
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

/// Сессия ответила и ждёт фоновый джоб моложе горизонта — busy=false,
/// сообщений нет, но живой джоб удерживает пост-обработку (#1823).
#[tokio::test]
async fn dreamer_skips_session_with_live_background_job() {
    let sessions = Arc::new(FakeSessions {
        background_busy_age: Some(20 * 60_000),
        ..FakeSessions::new()
    });
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0, "живой джоб — дримера нет");
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

/// Границы пробы: джобов нет и джоб старше горизонта — сессия берётся
/// (зависший джоб не запирает пост-обработку навсегда).
#[tokio::test]
async fn dreamer_takes_session_without_job_or_after_job_horizon() {
    for age in [None, Some(61 * 60_000)] {
        let sessions = Arc::new(FakeSessions {
            background_busy_age: age,
            ..FakeSessions::new()
        });
        sessions.extra.lock().unwrap().push(revived_target());
        let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
        assert_eq!(u.tick().await.unwrap(), 1, "джоб {age:?} не держит сессию");
        assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
    }
}

/// Обход списка, а не `find`: первый кандидат проходит синхронный
/// предикат, но удержан живым джобом — берётся второй. Старый `find`
/// остановился бы на первом и дример получил бы сессию с джобом.
#[tokio::test]
async fn dreamer_picks_next_candidate_after_held_job() {
    let sessions = Arc::new(FakeSessions {
        background_busy_by_session: Mutex::new(std::collections::HashMap::from([(
            "ses_held".to_string(),
            20 * 60_000,
        )])),
        ..FakeSessions::new()
    });
    {
        let mut extra = sessions.extra.lock().unwrap();
        extra.push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_held", "developer", "succeeded", 700, false)
        });
        extra.push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 32 * 60_000,
            ..fake_session("ses_free", "developer", "succeeded", 700, false)
        });
    }
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 1);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("ses_free"),
        "взят следующий за удержанным: {prompts:?}"
    );
}

/// Отказ пробы — fail-open: сессия берётся, но отказ назван warn-событием,
/// а не тихим Ok(None) (прецедент quota_gate).
#[tokio::test]
async fn dreamer_job_probe_error_is_loud_and_fail_open() {
    use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};

    let sessions = Arc::new(FakeSessions {
        jobs_err_sessions: Mutex::new(vec!["ses_target".to_string()]),
        ..FakeSessions::new()
    });
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(Arc::new(MemState(Mutex::default())), sessions.clone(), 7);

    let (guard, records) = trap_events();
    let spawned = u.tick().await.unwrap();
    drop(guard);
    assert_eq!(spawned, 1, "отказ пробы не останавливает дример");
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.job_probe_failed"),
        "отказ пробы назван событием: {records:?}"
    );
}

/// Сессия может жить на именованном исполнителе: дефолт отвечает
/// SessionNotFound, проба должна дойти до владельца сессии (#2150).
#[tokio::test]
async fn dreamer_job_probe_reaches_named_executor() {
    let default = Arc::new(FakeSessions {
        jobs_err_sessions: Mutex::new(vec!["ses_target".into()]),
        ..FakeSessions::new()
    });
    let named = Arc::new(FakeSessions {
        background_busy_age: Some(20 * 60_000),
        ..FakeSessions::new()
    });
    let router = SessionRouter::new(
        "default",
        default,
        vec![("node-b".into(), named)],
        std::collections::HashMap::new(),
    );
    assert_eq!(
        router.background_busy_any("ses_target").await.unwrap(),
        Some(20 * 60_000),
        "первый Ok выигрывает, отказ дефолта не маскирует живой джоб"
    );
}

/// Все исполнители отказали — Err со списком причин, а не тихий
/// «джобов нет»: решение fail-open принимает потребитель, факт виден.
#[tokio::test]
async fn dreamer_job_probe_aggregates_executor_failures() {
    let err_gateway = || {
        Arc::new(FakeSessions {
            jobs_err_sessions: Mutex::new(vec!["ses_target".to_string()]),
            ..FakeSessions::new()
        })
    };
    let router = SessionRouter::new(
        "default",
        err_gateway(),
        vec![("node-b".into(), err_gateway())],
        std::collections::HashMap::new(),
    );
    let err = router
        .background_busy_any("ses_target")
        .await
        .expect_err("все executor-ы отказали");
    let text = err.to_string();
    assert!(
        text.contains("default") && text.contains("node-b"),
        "{text}"
    );
}

/// Проба хвоста, как и проба джобов, обязана дойти до исполнителя,
/// которому принадлежит сессия: дефолт отвечает SessionNotFound.
#[tokio::test]
async fn dreamer_reply_probe_reaches_named_executor() {
    use crate::pipeline::degraded_list_support::RecordingGw;

    let default = RecordingGw::reply_failing();
    let named = Arc::new(FakeSessions {
        idle_reply: true,
        ..FakeSessions::new()
    });
    let router = SessionRouter::new(
        "default",
        default,
        vec![("node-b".into(), named)],
        std::collections::HashMap::new(),
    );
    let reply = router
        .last_assistant_reply_any("ses_target")
        .await
        .expect("reply probe")
        .expect("assistant reply");
    assert_eq!(reply.finish.as_deref(), Some("stop"));
}

/// Все исполнители отказали в пробе хвоста — Err со списком причин.
#[tokio::test]
async fn dreamer_reply_probe_aggregates_executor_failures() {
    use crate::pipeline::degraded_list_support::RecordingGw;

    let router = SessionRouter::new(
        "default",
        RecordingGw::reply_failing(),
        vec![("node-b".into(), RecordingGw::reply_failing())],
        std::collections::HashMap::new(),
    );
    let err = router
        .last_assistant_reply_any("ses_target")
        .await
        .expect_err("все executor-ы отказали");
    let text = err.to_string();
    assert!(
        text.contains("default") && text.contains("node-b"),
        "{text}"
    );
}

#[tokio::test]
async fn sessions_seed_marks_live_sessions_without_spawning() {
    // #2302/#2320: первый полный тик несеянного состояния помечает
    // живые сессии позицией их активности, шторма ретро-ранов нет.
    use crate::pipeline::degraded_list_support::has_exact_field;

    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 61 * 60_000,
            ..fake_session("ses_other", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    state.clear_sessions_seeded();
    let (guard, records) = trap_events();
    let spawned = u.tick().await.unwrap();
    drop(guard);
    assert_eq!(spawned, 0, "seed не спавнит");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "сессия помечена позицией активности"
    );
    assert_eq!(
        state.dreamer_mark("ses_other"),
        Some(DreamerMark::UpTo(DREAM_NOW - 61 * 60_000))
    );
    assert!(state.dreamer_sessions_seeded(), "seed зафиксирован");
    assert!(state.save_count() >= 1, "seed сохранён сразу");
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.sessions_seeded"),
        "seed виден в логе: {records:?}"
    );
    assert!(
        has_exact_field(&records, "rows", "2"),
        "rows называет число посеянных: {records:?}"
    );
}

#[tokio::test]
async fn dreamer_spawn_saves_state_in_same_tick() {
    // #2302/#2320 durability: save сразу после mark_dreamer в том же тике.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state.clone(), sessions, 7);
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(state.save_count(), 1, "ровно один save после метки спавна");
}

#[tokio::test]
async fn session_older_than_max_age_is_not_a_candidate() {
    // #2302/#2320 горизонт: старше dreamer_max_age_ms (7 суток в фикстуре)
    // — не кандидат даже без метки. Часы большие: DREAM_NOW мал для суток.
    let now = 40 * 24 * 60 * 60_000u64;
    let day_ms = 24 * 60 * 60_000u64;
    // Ровно горизонт (7 суток) — ещё кандидат: отсекается только
    // «старше» горизонта; мутант >= на границе краснеет здесь.
    for (age_days, expected) in [(8u64, 0usize), (7, 1), (4, 1), (6, 1)] {
        let state = Arc::new(MemState(Mutex::default()));
        state.mark_dreamer_sessions_seeded();
        let sessions = Arc::new(FakeSessions::new());
        sessions
            .extra
            .lock()
            .unwrap()
            .push(crate::ports::SessionInfo {
                updated_ms: now - age_days * day_ms,
                ..fake_session("ses_old", "developer", "succeeded", 700, false)
            });
        let u = DreamerUseCase {
            sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
            state,
            clock: Arc::new(FarNow(now)),
            models: Arc::new(crate::spawn_models::models_fixture()),
            checkout: "/tmp/checkout".into(),
            cup: 7,
            peak: PeakWindow::default(),
            tasks: None,
        };
        assert_eq!(
            u.tick().await.unwrap(),
            expected,
            "возраст {age_days} суток при горизонте 7 суток"
        );
    }
}

/// #3025: свежая дример-сессия в usage-лимите — посессионный проход не
/// спавнит новый носитель и не пингует в известное окно лимита (прецедент
/// 23.12: спавны дримеров на каждый законченный ход в окне 1308 GLM).
#[tokio::test]
async fn dreamer_pass_held_when_recent_dreamer_in_usage_limit_3025() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    *sessions.turn_probe.lock().unwrap() = Some(crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: "provider.quota".into(),
            status: Some(429),
            message:
                "{\"error\":{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour\"}}"
                    .into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(DREAM_NOW - 60_000),
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 60_000,
            ..fake_session("ses_dream_recent", "dreamer", "failed", 700, false)
        });
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "проход отложен окном лимита");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новый носитель не спавнится: {:?}",
        sessions.spawned.lock().unwrap()
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промптов нет: {:?}",
        sessions.prompts.lock().unwrap()
    );
}

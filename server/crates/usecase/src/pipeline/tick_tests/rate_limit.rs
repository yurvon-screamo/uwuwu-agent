//! Терминальный 429 хода в журнале сессии → фолбэк алиаса и continuation
//! (#2786): промпт отдаёт 200 сразу, отказ модели виден в ленте сообщений.

use super::*;
use crate::ports::{AssistantReply, TurnError, TurnProbe};

/// Часы вне пик-окна с управляемым now_ms (шаги для TTL-сценария).
pub(super) struct StepClock(std::sync::atomic::AtomicU64);

impl StepClock {
    pub(super) fn new(now_ms: u64) -> Self {
        Self(std::sync::atomic::AtomicU64::new(now_ms))
    }
    pub(super) fn set(&self, now_ms: u64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl Clock for StepClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 1140,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

pub(super) fn flash_fallback_models() -> Arc<crate::spawn_models::SpawnModels> {
    let raws: std::collections::HashMap<String, String> = [
        ("flash".to_string(), "test/flash-model#high".to_string()),
        ("common".to_string(), "test/common-model#high".to_string()),
        ("smart".to_string(), "test/smart-model#max".to_string()),
    ]
    .into_iter()
    .collect();
    let fallbacks: std::collections::HashMap<String, String> =
        [("flash".to_string(), "test/common-model#high".to_string())]
            .into_iter()
            .collect();
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| (key, alias.as_str().to_string()))
        .collect();
    Arc::new(
        crate::spawn_models::SpawnModels::from_config_with_fallbacks(
            &raws,
            &fallbacks,
            &assignments,
            PEAK_PROVIDER,
        )
        .expect("карта с фолбэком валидна"),
    )
}

pub(super) fn live_dev_task() -> Task {
    let mut t = task(37, Status::InProgress);
    t.set_priority(Priority::Medium);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_plan_live").unwrap(),
    );
    t.apply_fields(f);
    t
}

pub(super) fn rate_limit_reply(created_ms: u64, model: uwuwu_domain::ModelRef) -> AssistantReply {
    AssistantReply {
        created_ms,
        text: String::new(),
        finished: true,
        is_latest: true,
        finish: Some("error".into()),
        model: Some(model),
        error: Some(TurnError {
            kind: "provider.rate-limit".into(),
            status: None,
            message: "rate_limit_error: Usage limit reached for 5 hour".into(),
        }),
    }
}

/// #2875: concurrency-429 (1302) — журнал тот же, но свитча нет.
pub(super) fn concurrency_reply(created_ms: u64, model: uwuwu_domain::ModelRef) -> AssistantReply {
    AssistantReply {
        created_ms,
        text: String::new(),
        finished: true,
        is_latest: true,
        finish: Some("error".into()),
        model: Some(model),
        error: Some(TurnError {
            kind: "provider.rate-limit".into(),
            status: Some(429),
            message: "Rate limit reached for requests {\"error\":{\"code\":\"1302\"}}".into(),
        }),
    }
}

pub(super) fn success_reply(created_ms: u64, model: uwuwu_domain::ModelRef) -> AssistantReply {
    AssistantReply {
        created_ms,
        text: "готово".into(),
        finished: true,
        is_latest: true,
        finish: Some("stop".into()),
        model: Some(model),
        error: None,
    }
}

pub(super) fn large_activity_sessions(reply: AssistantReply) -> FakeSessions {
    let mut sessions = FakeSessions::new();
    // Активность заведомо новее часов теста — сталл-гейт не вмешивается.
    sessions.activity_ms = Some(9_000_000_000);
    sessions.assistant_reply = Mutex::new(Some(reply));
    sessions
}

/// #2786: терминальный 429 основной модели → switch на фолбэк + continuation
/// в ту же сессию; повторный тик тем же отказом промпт не дублирует.
#[tokio::test]
async fn journal_rate_limit_switches_fallback_and_continues_2786() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "flash-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "continuation-промпт доставлен");
    assert!(
        sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("ses_plan_live|test/common-model#high")),
        "сессия переключена на фолбэк-модель"
    );
    assert_eq!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("резервную"))
            .count(),
        1,
        "continuation-промпт ушёл один раз"
    );

    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "тот же отказ повторно не промптится");
    assert_eq!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("резервную"))
            .count(),
        1,
        "дубля continuation нет"
    );
}

/// #2875: concurrency-429 журнала не свитчит модель и не шлёт continuation —
/// ход долечивает ретрай плагина на основной модели.
#[tokio::test]
async fn journal_concurrency_limit_does_not_switch_model_2875() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(concurrency_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "flash-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "concurrency-429 continuation не шлёт");
    assert!(
        !sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("common-model")),
        "на фолбэк-модель не свитчимся"
    );
    assert_eq!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("резервную"))
            .count(),
        0,
        "continuation про резервную не уходит"
    );
}

/// #3024 (прод-инцидент 23.12): терминальный usage-отказ superseded —
/// сессию вручную продолжили на фолбэке. Проба ставит hold: модель на
/// основную не перебивается ни в этом тике, ни в следующем (когда сигнал
/// пробы уже погас, hold живёт TTL), continuation не дублируется.
#[tokio::test]
async fn superseded_usage_error_holds_fallback_without_clobber_3024() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(success_reply(
        2500,
        uwuwu_domain::ModelRef::new("test", "common-model"),
    ));
    *sessions.turn_probe.lock().unwrap() = Some(TurnProbe {
        error: Some(TurnError {
            kind: "provider.quota".into(),
            status: Some(429),
            message:
                "{\"error\":{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour\"}}"
                    .into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: true,
        death_created_ms: Some(1500),
    });
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.wakeups, 0,
        "superseded: continuation не нужен — ход уже продолжен"
    );
    let switched = sessions.switched_models.lock().unwrap().clone();
    assert!(
        switched.iter().all(|e| !e.contains("flash-model")),
        "актуализация на основную (flash) не перебивает фолбэк: {switched:?}"
    );
    assert_eq!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("резервную"))
            .count(),
        0,
        "continuation про резервную не уходит повторно"
    );

    // Сигнал пробы погас (хвост ушёл) — hold из первого тика держит цель.
    *sessions.turn_probe.lock().unwrap() = None;
    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "второй тик без пробуждений");
    let switched2 = sessions.switched_models.lock().unwrap().clone();
    assert!(
        switched2.iter().all(|e| !e.contains("flash-model")),
        "hold удерживает фолбэк и без свежего сигнала пробы: {switched2:?}"
    );
}

/// #3024: занятая (mid tool-loop) сессия — актуализация модели пропущена:
/// свитч ломает идущий ход на следующем шаге.
#[tokio::test]
async fn busy_tool_loop_session_model_not_actualized_3024() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(AssistantReply {
        created_ms: 2500,
        text: String::new(),
        finished: true,
        is_latest: true,
        finish: Some("tool-calls".into()),
        model: Some(uwuwu_domain::ModelRef::new("test", "flash-model")),
        error: None,
    });
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "busy-сессия без continuation");
    assert!(
        sessions.switched_models.lock().unwrap().is_empty(),
        "модель занятой сессии не перебивается: {:?}",
        sessions.switched_models.lock().unwrap()
    );
}

/// #3025: usage-отказ без фолбэка у алиаса — свежий отказ держит wakeup
/// в Deferred без промпта (прецедент foilcap#3023: пинг ревьюверу на smart
/// в известном лимите); протухший старше TTL — пробная актуализация идёт.
#[tokio::test]
async fn usage_limit_without_fallback_holds_wakeup_3025() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "flash-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        Arc::new(crate::spawn_models::models_fixture()),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "промпт в лимитную сессию не уходит");
    assert_eq!(out.wakeups_deferred, 1, "wakeup отложен hold окном лимита");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "никаких промптов: {:?}",
        sessions.prompts.lock().unwrap()
    );
    assert!(
        sessions.switched_models.lock().unwrap().is_empty(),
        "актуализации модели нет до промпта"
    );
}

#[tokio::test]
async fn usage_limit_without_fallback_stale_error_probes_again_3025() {
    // Возраст отказа старше TTL: hold не держит — тик актуализирует модель
    // (пробная попытка следующим промптом). Окно меряется возрастом отказа,
    // свежее состояние не нужно.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "flash-model"),
    ));
    let stale_now =
        1500 + crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS + 60_000;
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(stale_now)),
        sessions,
        Arc::new(crate::spawn_models::models_fixture()),
    );
    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "свежих комментов нет — промпта нет и тут");
    assert_eq!(out.wakeups_deferred, 0, "протухший отказ wakeup не держит");
    assert!(
        sessions
            .switched_models
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("flash-model")),
        "актуализация на основную пошла: {:?}",
        sessions.switched_models.lock().unwrap()
    );
}

/// Захват warn-событий `wakeup.rate_limit_fallback_failed` в потоке теста
/// (прецедент BlindShrinkCapture в write_tests).
#[derive(Default, Clone)]
struct RateLimitWarnCapture(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

struct RateLimitWarnVisitor(Vec<String>);

impl tracing::field::Visit for RateLimitWarnVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "event" | "slot" | "fallback" | "error_type" => {
                self.0.push(format!("{}={}", field.name(), value));
            }
            _ => {}
        }
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "number" {
            self.0.push(format!("number={value}"));
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        // Поля с %Display (fallback, error_type) tracing отдаёт сюда.
        match field.name() {
            "fallback" | "error_type" => {
                self.0.push(format!("{}={value:?}", field.name()));
            }
            _ => {}
        }
    }
}

impl<S> tracing_subscriber::layer::Layer<S> for RateLimitWarnCapture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().level() != &tracing::Level::WARN {
            return;
        }
        let mut visitor = RateLimitWarnVisitor(Vec::new());
        event.record(&mut visitor);
        if visitor
            .0
            .iter()
            .any(|f| f == "event=wakeup.rate_limit_fallback_failed")
        {
            self.0
                .lock()
                .expect("захват warn фолбэка")
                .push(visitor.0.join(" "));
        }
    }
}

/// #2817: первый отказ уже на фолбэк-модели (карта пуста) пишет ровно один
/// warn `wakeup.rate_limit_fallback_failed`; повтор того же ответа тихий,
/// новый ответ — второй warn; switch/continuation на фолбэке нет.
#[tokio::test]
async fn first_rate_limit_failure_on_fallback_warns_once_2817() {
    use tracing_subscriber::prelude::*;
    let capture = RateLimitWarnCapture::default();
    let dispatcher = tracing::Dispatch::new(tracing_subscriber::registry().with(capture.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatcher);

    let state = Arc::new(MemState(Mutex::default()));
    let sessions = large_activity_sessions(rate_limit_reply(
        1500,
        uwuwu_domain::ModelRef::new("test", "common-model"),
    ));
    let (u, _, sessions, _) = fixture_usecase_with_models(
        vec![live_dev_task()],
        Vec::new(),
        state,
        Arc::new(StepClock::new(2000)),
        sessions,
        flash_fallback_models(),
    );

    let out = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "на фолбэке переключения дальше нет");
    let events = capture.0.lock().expect("захват warn фолбэка").clone();
    assert_eq!(
        events.len(),
        1,
        "первый отказ на фолбэке — ровно один warn: {events:?}"
    );
    let first = &events[0];
    for needle in [
        "number=37",
        "slot=dev",
        "fallback=",
        "test/common-model",
        "error_type=",
        "provider.rate-limit",
    ] {
        assert!(first.contains(needle), "warn несёт {needle}: {first}");
    }

    let out2 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "повтор того же ответа не будит");
    assert_eq!(
        capture.0.lock().expect("захват warn фолбэка").len(),
        1,
        "повтор того же ответа — второй записи нет"
    );

    *sessions.assistant_reply.lock().unwrap() = Some(rate_limit_reply(
        3000,
        uwuwu_domain::ModelRef::new("test", "common-model"),
    ));
    let out3 = u.run(&peak_plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out3.wakeups, 0, "новый отказ на фолбэке тоже без wakeup");
    assert_eq!(
        capture.0.lock().expect("захват warn фолбэка").len(),
        2,
        "новый терминальный ответ на фолбэке — второй warn"
    );
    let switched = sessions.switched_models.lock().unwrap().clone();
    assert!(
        switched
            .iter()
            .all(|s| s.contains("test/common-model#high")),
        "switch только на удерживаемый фолбэк (актуализация модели тика), recovery-switch нет: {switched:?}"
    );
    assert_eq!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("резервную"))
            .count(),
        0,
        "continuation на фолбэке нет"
    );
}

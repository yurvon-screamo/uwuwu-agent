//! Терминальный 429 хода в журнале сессии → фолбэк алиаса и continuation
//! (#2786): промпт отдаёт 200 сразу, отказ модели виден в ленте сообщений.

use super::*;
use crate::ports::{AssistantReply, TurnError};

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

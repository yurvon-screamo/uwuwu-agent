//! Пин форварда пробы терминального хода через бюджет-обёртку (#2793).
//! Вынесено из budget_tests: рост бейзлайна размеров файла не нужен (прецедент
//! gate_timeout_pin_tests.rs). Без явного форварда вступает дефолт трейта
//! (ошибка только из ассистента, `idle_outcome: None`) — idle-носитель
//! repeatedly-формы теряется, возврат мёртвого хода не срабатывает.

use super::budget::BudgetedSessions;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use uwuwu_domain::SpawnBudget;
use uwuwu_usecase::{
    AgentSessionGateway, AssistantReply, Clock, Liveness, SessionInfo, SessionSpec, TurnError,
    TurnProbe, UsecaseResult,
};

/// Гейтвей-заглушка: `last_turn_probe` отдаёт значение, которое дефолт
/// трейта дать не может (`idle_outcome: Some("failed")`), а
/// `last_assistant_reply` — `Ok(None)`, чтобы дефолт вернул пустоту.
#[derive(Default)]
struct ProbeInner;

#[async_trait]
impl AgentSessionGateway for ProbeInner {
    async fn create_session(&self, _s: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_stub".into())
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn background_busy(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn last_turn_probe(&self, _s: &str) -> UsecaseResult<Option<TurnProbe>> {
        Ok(Some(probe_value()))
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
}

struct ConstClock;
impl Clock for ConstClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 0,
            weekday: 1,
        }
    }
    fn now_ms(&self) -> u64 {
        1000
    }
}

fn probe_value() -> TurnProbe {
    TurnProbe {
        error: Some(TurnError {
            kind: "aborted".into(),
            status: None,
            message: "Execution was interrupted repeatedly; will not be resumed".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(42),
    }
}

#[tokio::test]
async fn last_turn_probe_forwards_inner_probe_without_budget() {
    // #2793: форвард `BudgetedSessions::last_turn_probe` — обязателен явно.
    // Дефолт трейта (через `last_assistant_reply = None`) вернул бы
    // Ok(None): idle-носитель repeatedly-формы теряется, эскалация
    // паркует строку как до фикса. Значение `idle_outcome` — маркер,
    // которого дефолт дать не может; бюджет спавна пробой не тратится.
    let budgeted = BudgetedSessions::with_shared(
        Arc::new(ProbeInner),
        Arc::new(Mutex::new(SpawnBudget::new(
            1,
            uwuwu_usecase::runtime_values::spawn_budget_window_ms(),
        ))),
        Arc::new(ConstClock),
    );
    let probe = budgeted
        .last_turn_probe("ses_x")
        .await
        .expect("проба хода не должна падать")
        .expect("форвард обязан вернуть пробу inner, а не дефолт Ok(None)");
    assert_eq!(
        probe,
        probe_value(),
        "форвард отдаёт TurnProbe inner дословно (idle_outcome и смерть целы)"
    );
    assert_eq!(
        probe.idle_outcome.as_deref(),
        Some("failed"),
        "idle-носитель не потерян под дефолтом трейта"
    );
    assert!(
        budgeted.spawn_allowed(),
        "проба хода не тронула бюджет спавна: слот капа цел"
    );
}

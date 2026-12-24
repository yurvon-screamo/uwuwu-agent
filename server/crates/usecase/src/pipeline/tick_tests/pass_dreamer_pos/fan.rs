//! Веер `SessionRouter::last_activity_any` по исполнителям (#2961).

use crate::error::UsecaseResult;
use crate::ports::{
    AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec, TurnProbe,
};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::collections::HashMap;

/// Ответ исполнителя на пробу хвоста.
enum Tail {
    None,
    Some(u64),
    Fail,
}

struct TailGw(Tail);

#[async_trait]
impl AgentSessionGateway for TailGw {
    async fn create_session(&self, _s: &SessionSpec) -> UsecaseResult<String> {
        unreachable!()
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        unreachable!()
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        unreachable!()
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        unreachable!()
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        unreachable!()
    }
    async fn background_busy(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        unreachable!()
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        match self.0 {
            Tail::None => Ok(None),
            Tail::Some(ms) => Ok(Some(ms)),
            Tail::Fail => Err(crate::error::UsecaseError::Session(
                "хвост недоступен".into(),
            )),
        }
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        unreachable!()
    }
    async fn last_turn_probe(&self, _s: &str) -> UsecaseResult<Option<TurnProbe>> {
        unreachable!()
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        unreachable!()
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        unreachable!()
    }
}

fn router(first: Tail, second: Tail) -> SessionRouter {
    SessionRouter::new(
        "a",
        std::sync::Arc::new(TailGw(first)),
        vec![("b".into(), std::sync::Arc::new(TailGw(second)))],
        HashMap::new(),
    )
}

#[tokio::test]
async fn fan_skips_none_and_takes_first_some() {
    assert_eq!(
        router(Tail::None, Tail::Some(7))
            .last_activity_any("s")
            .await
            .unwrap(),
        Some(7)
    );
    assert_eq!(
        router(Tail::Some(5), Tail::Some(7))
            .last_activity_any("s")
            .await
            .unwrap(),
        Some(5)
    );
}

#[tokio::test]
async fn fan_all_none_is_none() {
    assert_eq!(
        router(Tail::None, Tail::None)
            .last_activity_any("s")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn fan_mixed_none_and_err_is_err() {
    // Отказавший исполнитель мог оказаться владельцем: тишина не скрывает
    // отказ, вызывающая сторона отвечает warn и берёт карточку.
    let err = router(Tail::None, Tail::Fail)
        .last_activity_any("s")
        .await
        .expect_err("отказ без единого `Some` — Err");
    assert!(err.to_string().contains('b'), "{err}");
}

#[tokio::test]
async fn fan_all_err_names_executors() {
    let err = router(Tail::Fail, Tail::Fail)
        .last_activity_any("s")
        .await
        .expect_err("все отказали");
    let text = err.to_string();
    assert!(text.contains('a') && text.contains('b'), "{text}");
}

//! Фейки шлюза/часов для пинов пробы доставки (#2610, S1).

use crate::error::UsecaseError;
use crate::ports::{
    AgentSessionGateway, AssistantReply, Clock, Liveness, SessionInfo, SessionSpec,
};
use async_trait::async_trait;
use std::sync::Mutex;
use uwuwu_domain::UtcMinute;

pub(super) struct FixedClock(pub(super) u64);
impl Clock for FixedClock {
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

#[derive(Clone)]
pub(super) enum ShellOutcome {
    Output(String),
    None,
    Err(String),
}

pub(super) struct FakeGateway {
    pub(super) create_fails: bool,
    pub(super) shell: ShellOutcome,
    pub(super) list: Vec<SessionInfo>,
    pub(super) created: Mutex<Vec<SessionSpec>>,
    pub(super) deleted: Mutex<Vec<String>>,
    pub(super) commands: Mutex<Vec<String>>,
}

impl FakeGateway {
    pub(super) fn new(shell: ShellOutcome) -> Self {
        Self {
            create_fails: false,
            shell,
            list: Vec::new(),
            created: Mutex::new(Vec::new()),
            deleted: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
        }
    }
    pub(super) fn session(id: &str, title: &str, updated_ms: u64, busy: bool) -> SessionInfo {
        SessionInfo {
            id: id.to_string(),
            title: title.to_string(),
            agent: String::new(),
            directory: String::new(),
            updated_ms,
            parent_id: None,
            outcome: String::new(),
            total_tokens: 0,
            busy,
        }
    }
}

#[async_trait]
impl AgentSessionGateway for FakeGateway {
    async fn create_session(&self, spec: &SessionSpec) -> crate::error::UsecaseResult<String> {
        if self.create_fails {
            return Err(UsecaseError::Session("executor down".into()));
        }
        self.created.lock().expect("lock").push(spec.clone());
        Ok("probe-session".to_string())
    }
    async fn prompt(&self, _s: &str, _t: &str) -> crate::error::UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(
        &self,
        _s: &str,
        _n: &str,
        _a: &str,
        _b: u64,
    ) -> crate::error::UsecaseResult<()> {
        Ok(())
    }
    async fn run_shell(
        &self,
        _s: &str,
        command: &str,
        _b: u64,
    ) -> crate::error::UsecaseResult<Option<String>> {
        self.commands
            .lock()
            .expect("lock")
            .push(command.to_string());
        match &self.shell {
            ShellOutcome::Output(t) => Ok(Some(t.clone())),
            ShellOutcome::None => Ok(None),
            ShellOutcome::Err(e) => Err(UsecaseError::Session(e.clone())),
        }
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn delete_session(&self, session: &str) -> crate::error::UsecaseResult<()> {
        self.deleted.lock().expect("lock").push(session.to_string());
        Ok(())
    }
    async fn last_activity_ms(&self, _s: &str) -> crate::error::UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(
        &self,
        _s: &str,
    ) -> crate::error::UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> crate::error::UsecaseResult<Vec<SessionInfo>> {
        Ok(self.list.clone())
    }
    async fn export_session(&self, _s: &str) -> crate::error::UsecaseResult<String> {
        Ok(String::new())
    }
}

/// Пин экранирования ветки (#2610): объявлен здесь, а не в
/// branch_probe_tests.rs, — тот файл на лимите канона 200 строк.
#[path = "quoting_tests.rs"]
pub(super) mod quoting_tests;

/// Пин лога исхода пробы (#2709): тот же лимит родителя.
#[path = "outcome_log_tests.rs"]
pub(super) mod outcome_log_tests;

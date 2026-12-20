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
    /// Задержка каждого run_shell (мс): пин duration_ms (#2709, Low
    /// ревью раунда 1) — значение длительности защищено снизу.
    pub(super) shell_delay_ms: u64,
    pub(super) shell: ShellOutcome,
    /// Очередь ответов по вызовам run_shell (#2708): примитивная
    /// цепочка пробы — серия команд; очередь непуста — ответы
    /// берутся из неё по порядку, иначе fallback `shell`.
    pub(super) shell_queue: Mutex<std::collections::VecDeque<ShellOutcome>>,
    pub(super) list: Vec<SessionInfo>,
    pub(super) created: Mutex<Vec<SessionSpec>>,
    pub(super) deleted: Mutex<Vec<String>>,
    pub(super) commands: Mutex<Vec<String>>,
}

impl FakeGateway {
    pub(super) fn new(shell: ShellOutcome) -> Self {
        Self {
            create_fails: false,
            shell_delay_ms: 0,
            shell,
            shell_queue: Mutex::new(std::collections::VecDeque::new()),
            list: Vec::new(),
            created: Mutex::new(Vec::new()),
            deleted: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
        }
    }

    /// Заполнить очередь ответов цепочки: каждый Output — вывод
    /// одной команды по порядку вызовов.
    pub(super) fn queue_outputs(&self, outs: &[&str]) {
        let mut q = self.shell_queue.lock().expect("lock");
        for o in outs {
            q.push_back(ShellOutcome::Output((*o).to_string()));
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
        if self.shell_delay_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(self.shell_delay_ms)).await;
        }
        self.commands
            .lock()
            .expect("lock")
            .push(command.to_string());
        let outcome = {
            let mut q = self.shell_queue.lock().expect("lock");
            q.pop_front()
        };
        match outcome.unwrap_or_else(|| self.shell.clone()) {
            ShellOutcome::Output(t) => Ok(Some(t)),
            ShellOutcome::None => Ok(None),
            ShellOutcome::Err(e) => Err(UsecaseError::Session(e)),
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

/// Дополнительные пины (#2708) — см. extra_tests.rs.
#[path = "extra_tests.rs"]
pub(super) mod extra_tests;

/// Пин лога исхода пробы (#2709): тот же лимит родителя.
#[path = "outcome_log_tests.rs"]
pub(super) mod outcome_log_tests;

/// Захват tracing-событий пина исхода пробы (#2709, Low раунда 1).
#[path = "outcome_capture.rs"]
pub(crate) mod outcome_capture;

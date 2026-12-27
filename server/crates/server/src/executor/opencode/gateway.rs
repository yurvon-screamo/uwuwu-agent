use super::*;
use async_trait::async_trait;

#[async_trait]
impl AgentSessionGateway for OpencodeClient {
    async fn create_session(&self, spec: &SessionSpec) -> UsecaseResult<String> {
        self.create_session_op(spec).await
    }

    async fn mcp_preflight(&self, directory: &str) -> UsecaseResult<()> {
        self.mcp_preflight_op(directory).await
    }

    async fn mcp_surface_refresh(
        &self,
        directory: &str,
    ) -> UsecaseResult<uwuwu_usecase::McpSurfaceOutcome> {
        self.mcp_surface_refresh_op(directory).await
    }

    async fn prompt(&self, session: &str, text: &str) -> UsecaseResult<()> {
        self.prompt_op(session, text).await
    }

    async fn switch_agent(&self, session: &str, agent: uwuwu_domain::Agent) -> UsecaseResult<()> {
        self.switch_agent_op(session, agent).await
    }

    async fn switch_model(
        &self,
        session: &str,
        model: uwuwu_domain::SpawnModel,
    ) -> UsecaseResult<bool> {
        self.switch_model_op(session, model).await
    }

    async fn run_command(
        &self,
        session: &str,
        name: &str,
        args: &str,
        budget_ms: u64,
    ) -> UsecaseResult<()> {
        self.run_command_op(session, name, args, budget_ms).await
    }

    async fn liveness(&self, session: &str) -> Liveness {
        self.liveness_op(session).await
    }

    async fn delete_session(&self, session: &str) -> UsecaseResult<()> {
        self.delete_session_op(session).await
    }

    async fn abort_session(&self, session: &str) -> UsecaseResult<()> {
        self.abort_session_op(session).await
    }

    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        self.list_sessions_op().await
    }

    async fn export_session(&self, session: &str) -> UsecaseResult<String> {
        self.export_session_op(session).await
    }

    async fn last_activity_ms(&self, session: &str) -> UsecaseResult<Option<u64>> {
        self.last_activity_ms_op(session).await
    }

    async fn compaction_running_ms(&self, session: &str) -> UsecaseResult<Option<u64>> {
        self.compaction_running_ms_op(session).await
    }

    async fn last_assistant_reply(&self, session: &str) -> UsecaseResult<Option<AssistantReply>> {
        self.last_assistant_reply_op(session).await
    }

    async fn last_turn_probe(&self, session: &str) -> UsecaseResult<Option<TurnProbe>> {
        self.last_turn_probe_op(session).await
    }

    async fn run_shell(
        &self,
        session: &str,
        command: &str,
        budget_ms: u64,
    ) -> UsecaseResult<Option<String>> {
        self.run_shell_op(session, command, budget_ms).await
    }

    async fn context_usage_pct(
        &self,
        session: &str,
        model: &ModelRef,
    ) -> UsecaseResult<Option<f64>> {
        self.context_usage_pct_op(session, model).await
    }

    async fn compact_session(&self, session: &str) -> UsecaseResult<()> {
        self.compact_session_op(session).await
    }

    async fn context_tokens(&self, session: &str) -> UsecaseResult<Option<u64>> {
        self.context_tokens_op(session).await
    }

    async fn move_session(&self, session: &str, directory: &str) -> UsecaseResult<()> {
        self.move_session_op(session, directory).await
    }

    async fn background_busy(&self, session: &str) -> UsecaseResult<Option<u64>> {
        self.background_busy_op(session).await
    }
}

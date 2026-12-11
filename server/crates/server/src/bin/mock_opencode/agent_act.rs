use super::agent::{agent_question, agent_stage, agent_succeed};
use super::logic::{mcp_call, task_number_of, wave_numbers};
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn agent_actions(
    session: &MockSession,
    prompt_text: &str,
    stage: &str,
    status: &str,
    verdict: &str,
    mcp_url: &str,
    mcp_token: &str,
    mcp_project: &str,
) {
    let project_of = |args: Value| {
        let mut args = args;
        if !mcp_project.is_empty() {
            args["project"] = Value::String(mcp_project.to_string());
        }
        args
    };
    if wave_numbers(prompt_text).is_empty() {
        if let Some(number) = task_number_of(&session.title) {
            tracing::info!(event = "mock.agent_work", id = %session.id,
                agent = %session.agent, number, status = %status, "агент действует");
            mcp_call(
                mcp_url,
                mcp_token,
                "task_comment",
                project_of(json!({ "number": number, "text": format!("[мок] {verdict}") })),
            )
            .await;
            if !status.is_empty() {
                mcp_call(
                    mcp_url,
                    mcp_token,
                    "task_edit",
                    project_of(json!({ "number": number, "status": status })),
                )
                .await;
            }
        }
    } else {
        // волны аналитики (#1135): номера строк из промпта. Аналитик:
        // первая строка — проработка (→ Review Analys), остальные —
        // дубли (close not_planned). Ревьювер: все строки — вердикт.
        let nums = wave_numbers(prompt_text);
        tracing::info!(event = "mock.agent_work", id = %session.id,
            agent = %session.agent, rows = nums.len(), status = %status, "волновая работа");
        let (first, rest) = nums.split_first().expect("непустая волна");
        mcp_call(
            mcp_url,
            mcp_token,
            "task_comment",
            project_of(json!({ "number": first, "text": format!("[мок] {verdict}") })),
        )
        .await;
        if !status.is_empty() {
            mcp_call(
                mcp_url,
                mcp_token,
                "task_edit",
                project_of(json!({ "number": first, "status": status })),
            )
            .await;
        }
        for n in rest {
            if stage == "analys" {
                mcp_call(
                    mcp_url,
                    mcp_token,
                    "task_close",
                    project_of(json!({ "number": n, "not_planned": true })),
                )
                .await;
            } else {
                mcp_call(
                    mcp_url,
                    mcp_token,
                    "task_comment",
                    project_of(json!({ "number": n, "text": format!("[мок] {verdict}") })),
                )
                .await;
                if !status.is_empty() {
                    mcp_call(
                        mcp_url,
                        mcp_token,
                        "task_edit",
                        project_of(json!({ "number": n, "status": status })),
                    )
                    .await;
                }
            }
        }
    }
}

pub(super) async fn work_like_agent(
    store: Arc<Store>,
    mcp_url: String,
    mcp_token: String,
    session: MockSession,
    prompt_text: String,
    step_ms: u64,
) {
    tokio::time::sleep(Duration::from_millis(step_ms)).await;
    let mcp_project = cfg("MOCK_MCP_PROJECT", "");
    if agent_question(
        &store,
        &session,
        &prompt_text,
        &mcp_url,
        &mcp_token,
        &mcp_project,
    )
    .await
    {
        return;
    }
    let (stage, status, verdict, silent_hold) = agent_stage(
        &store,
        &session,
        &prompt_text,
        &mcp_url,
        &mcp_token,
        &mcp_project,
    )
    .await;
    if silent_hold {
        agent_succeed(&store, &session.id);
        return;
    }
    agent_actions(
        &session,
        &prompt_text,
        stage,
        status,
        verdict,
        &mcp_url,
        &mcp_token,
        &mcp_project,
    )
    .await;
    agent_succeed(&store, &session.id);
    {
        let mut sessions = store.sessions.lock().expect("store");
        if let Some(s) = sessions.get_mut(&session.id) {
            s.tokens_in = 900;
            s.tokens_out = 100;
        }
    }
    tracing::info!(event = "mock.agent_done", id = %session.id, "сессия завершена");
}

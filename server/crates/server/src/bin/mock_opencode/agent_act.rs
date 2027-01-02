use super::agent::{agent_question, agent_stage, agent_succeed, AgentVerdict};
use super::logic::{mcp_call, mcp_with_session, task_number_of, wave_numbers, McpCtx};
use super::*;

pub(super) async fn agent_actions(
    session: &MockSession,
    prompt_text: &str,
    verdict_of_stage: &AgentVerdict,
    mcp: &McpCtx,
) {
    let status = verdict_of_stage.status;
    let verdict = verdict_of_stage.verdict;
    if pair_actions(session, prompt_text, verdict_of_stage, mcp).await {
        return;
    }
    if wave_numbers(prompt_text).is_empty() {
        if let Some(number) = task_number_of(&session.title) {
            tracing::info!(event = "mock.agent_work", id = %session.id,
                agent = %session.agent, number, status = %status, "агент действует");
            mcp_call(
                &mcp.base,
                &mcp.token,
                "task_comment",
                mcp.session_of(
                    &session.id,
                    mcp.project_of(json!({ "number": number, "text": format!("[мок] {verdict}") })),
                ),
            )
            .await;
            if !status.is_empty() {
                mcp_call(
                    &mcp.base,
                    &mcp.token,
                    "task_edit",
                    mcp.project_of(json!({ "number": number, "status": status })),
                )
                .await;
            }
        }
    } else {
        // волны аналитики (#1135): номера строк из промпта. Аналитик:
        // первая строка — проработка (→ Todo, этап ревью аналитики
        // удалён #2968), остальные — дубли (close not_planned).
        let nums = wave_numbers(prompt_text);
        tracing::info!(event = "mock.agent_work", id = %session.id,
            agent = %session.agent, rows = nums.len(), status = %status, "волновая работа");
        let (first, rest) = nums.split_first().expect("непустая волна");
        mcp_call(
            &mcp.base,
            &mcp.token,
            "task_comment",
            mcp.session_of(
                &session.id,
                mcp.project_of(json!({ "number": first, "text": format!("[мок] {verdict}") })),
            ),
        )
        .await;
        if !status.is_empty() {
            mcp_call(
                &mcp.base,
                &mcp.token,
                "task_edit",
                mcp.project_of(json!({ "number": first, "status": status })),
            )
            .await;
        }
        for n in rest {
            mcp_call(
                &mcp.base,
                &mcp.token,
                "task_comment",
                mcp.session_of(
                    &session.id,
                    mcp.project_of(json!({ "number": n, "text": format!("[мок] {verdict}") })),
                ),
            )
            .await;
            if !status.is_empty() {
                mcp_call(
                    &mcp.base,
                    &mcp.token,
                    "task_edit",
                    mcp.project_of(json!({ "number": n, "status": status })),
                )
                .await;
            }
        }
    }
}

/// Батч мастер-пары (uwuwu#3258): рабочий список из промпта пары → коммент
/// и канон-переход на каждую строку; дев ставит PR-ячейку батча, ревьювер
/// несёт вердикт ключом. true — промпт пары обработан.
pub(super) async fn pair_actions(
    session: &MockSession,
    prompt_text: &str,
    verdict_of_stage: &AgentVerdict,
    mcp: &McpCtx,
) -> bool {
    let header = if prompt_text.contains(uwuwu_usecase::FAST_PAIR_DEV_MARKER) {
        "do them now"
    } else if prompt_text.contains(uwuwu_usecase::FAST_PAIR_REVIEW_MARKER) {
        "Rows to review now"
    } else if prompt_text.contains(uwuwu_usecase::FAST_PAIR_FINISH_MARKER) {
        "finish them now"
    } else {
        return false;
    };
    let is_dev = header == "do them now";
    // финиш батча (uwuwu#3398, #3459): PR моком не мержится, строки
    // остаются в Review владельца, финиш помечается automerge off
    let is_finish = header == "finish them now";
    let status = verdict_of_stage.status;
    let verdict = verdict_of_stage.verdict;
    let nums = super::pair_rows::fast_pair_rows(prompt_text, header);
    tracing::info!(event = "mock.agent_work", id = %session.id,
        agent = %session.agent, rows = nums.len(), status = %status, "батч мастер-пары");
    for n in nums {
        mcp_call(
            &mcp.base,
            &mcp.token,
            "task_comment",
            mcp.session_of(
                &session.id,
                mcp.project_of(json!({ "number": n, "text": format!("[мок] {verdict}") })),
            ),
        )
        .await;
        if status.is_empty() {
            continue;
        }
        if is_finish {
            mcp_call(
                &mcp.base,
                &mcp.token,
                "task_edit",
                mcp.project_of(json!({ "number": n, "automerge": false })),
            )
            .await;
            continue;
        }
        let mut edit = json!({ "number": n, "status": status });
        if is_dev {
            edit["pr"] = json!(cfg("MOCK_FAST_PR", "https://github.com/mock/repo/pull/1"));
        } else if status == "Review" {
            edit["verdict"] = json!("approve");
        } else {
            edit["verdict"] = json!("request_changes");
        }
        mcp_call(&mcp.base, &mcp.token, "task_edit", mcp.project_of(edit)).await;
    }
    true
}

/// «Работа агента»: sleep → стадия из промпта → коммент + канон-переход
/// через MCP uwuwu → succeeded.
pub(super) async fn work_like_agent(
    store: Arc<Store>,
    mcp_url: String,
    mcp_token: String,
    session: MockSession,
    prompt_text: String,
    step_ms: u64,
) {
    tokio::time::sleep(Duration::from_millis(step_ms)).await;
    // проект MCP-вызовов: изолированные стенды (#1135 fullwave) гонят конфиг
    // без uwuwu — без project сервер дефолтит uwuwu и отклоняет вызов.
    // Дефолт пустой (прод-сценарии с uwuwu в конфиге работают как раньше).
    let mcp = McpCtx {
        base: mcp_url,
        token: mcp_token,
        project: cfg("MOCK_MCP_PROJECT", ""),
        with_session: mcp_with_session(),
    };
    if agent_question(&store, &session, &prompt_text, &mcp).await {
        return;
    }
    let verdict = agent_stage(&store, &session, &prompt_text, &mcp).await;
    if verdict.silent_hold {
        // тихий ход: завершён, постов нет — будить нечем, выходим до
        // task_comment/task_edit (лента и статус не тронуты). Ход при
        // этом закрыт: busy снят, idle поставлен — следующий промпт
        // (вопрос роли, #2007) обязан найти сессию свободной.
        agent_succeed(&store, &session.id);
        return;
    }
    agent_actions(&session, &prompt_text, &verdict, &mcp).await;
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

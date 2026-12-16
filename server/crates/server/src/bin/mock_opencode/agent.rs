use super::logic::{
    action_for_status, mcp_call, scripted_verdict, stage_action_of_prompt, task_number_of, McpCtx,
};
use super::*;

pub(super) fn agent_succeed(store: &Store, id: &str) {
    let mut sessions = store.sessions.lock().expect("store");
    if let Some(s) = sessions.get_mut(id) {
        s.busy = false;
        s.updated_ms = now_ms();
        s.idle_ms = now_ms();
        s.outcome = "succeeded".into();
    }
}

pub(super) struct AgentVerdict {
    pub(super) stage: &'static str,
    pub(super) status: &'static str,
    pub(super) verdict: &'static str,
    pub(super) silent_hold: bool,
    /// Канал поста вердикта (#2687): None — дефолт сервера (user);
    /// сценарий test:fail несёт вердикт в канале test, как прод-тестер.
    pub(super) channel: Option<&'static str>,
}

pub(super) async fn agent_question(
    store: &Store,
    session: &MockSession,
    prompt_text: &str,
    mcp: &McpCtx,
) -> bool {
    // Вопрос роли (#2007): промпт вопроса — не стадия. Мок отвечает
    // task_answer и НЕ двигает статус строки (контракт хода сохранён).
    if let Some(rest) = prompt_text.strip_prefix(uwuwu_usecase::QUESTION_PROMPT_MARKER) {
        let qid = format!(
            "q-{}",
            rest.split(" to your role")
                .next()
                .unwrap_or_default()
                .trim()
        );
        let number = rest.split("on task #").nth(1).and_then(|tail| {
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok()
        });
        if let Some(number) = number {
            tracing::info!(event = "mock.question_answer", qid = %qid, number,
                "мок отвечает на вопрос роли");
            mcp_call(
                &mcp.base,
                &mcp.token,
                "task_answer",
                mcp.project_of(json!({
                    "number": number,
                    "qid": qid,
                    "text": "[мок] ответ роли по существу",
                    "by": "role",
                    "session": session.id,
                })),
            )
            .await;
        }
        agent_succeed(store, &session.id);
        return true;
    }
    false
}

/// Текущий статус строки из task_get для wakeup-хода: (статус перехода,
/// текст вердикта) по `action_for_status`.
async fn wakeup_status(
    session: &MockSession,
    mcp: &McpCtx,
) -> Option<(&'static str, &'static str)> {
    let number = task_number_of(&session.title)?;
    let reply = mcp_call(
        &mcp.base,
        &mcp.token,
        "task_get",
        mcp.project_of(json!({ "number": number })),
    )
    .await;
    let line = reply.lines().next()?;
    let cur = line.split("— ").nth(1)?;
    Some(action_for_status(cur))
}

pub(super) async fn agent_stage(
    store: &Store,
    session: &MockSession,
    prompt_text: &str,
    mcp: &McpCtx,
) -> AgentVerdict {
    let (stage, mut status, mut verdict) =
        stage_action_of_prompt(prompt_text).unwrap_or(("other", "", "сводка (мок)"));
    // test:hold — тихий ход (#1607): пост в ленту не пишется, статус не
    // двигается; флаг — мимо безусловного task_comment ниже.
    let mut silent_hold = false;
    let mut channel: Option<&'static str> = None;
    // wakeup: стадию из промпта не извлечь — действуем по текущему
    // статусу строки (дев дорабатывает, ревью подтверждают)
    if stage == "other" && prompt_text.starts_with("Wakeup") {
        if let Some((s, v)) = wakeup_status(session, mcp).await {
            status = s;
            verdict = v;
        }
    }
    // сценарный вердикт ревью-стадии (MOCK_VERDICTS): request_changes
    // возвращает строку по канону (plan → Design, result → In Progress,
    // analys-review → Analys); суффикс «+die» одновременно убивает сессии
    // строки (кроме текущей) — ре-энтри в форме инцидента #1046
    if let Some(v) = scripted_verdict(&store.verdicts, stage) {
        let die = v.ends_with("+die");
        if v.trim_end_matches("+die").ends_with(":request_changes") {
            match stage {
                "plan" => {
                    status = "Design";
                    verdict = "план request_changes (мок) — возврат на утряску";
                }
                "result" => {
                    status = "In Progress";
                    verdict = "ревью request_changes (мок) — на доработку";
                }
                "test-review" => {
                    status = "Тестирование";
                    verdict = "тест-ревью request_changes (мок) — находки тестировщику";
                }
                "analys-review" => {
                    status = "Analys";
                    verdict = "ревью аналитики: request_changes (мок) — возврат в Analys";
                }
                _ => {}
            }
            if die {
                let keep = session.id.clone();
                store
                    .sessions
                    .lock()
                    .expect("store")
                    .retain(|id, _| *id == keep);
                tracing::info!(
                    event = "mock.env_died",
                    "сценарий +die: сессии строки убиты (respawn-путь)"
                );
            }
        } else if stage == "test" && v == "test:review" {
            // pass без тест-коммитов: тестировщик ведёт в Review мимо
            // ревью тестирования (#1413 — гиркин «без тестовых коммитов»)
            status = "Review";
            verdict = "тест pass, без тест-коммитов (мок)";
        } else if stage == "test" && v == "test:hold" {
            // строка остаётся в Testing без единого поста: тестер
            // отработал ход (idle), вердикт не двигает статус и не пишет
            // в ленту — детерминированный стенд повторного входа (#1607:
            // хвост пуст, вход доставляет re-entry wake, не wakeup).
            // Статус не трогаем (дефолт стадии не применяется —
            // silent_hold выходит до task_edit).
            silent_hold = true;
        } else if stage == "test" && v == "test:fail" {
            // fail-цикл (#2687): вердикт — в канал test (как прод-тестер:
            // отчёт раньше статуса), строка — в In Progress. Доставка
            // wakeup'ом dev-сессии сквозь границу пар — предмет стенда
            // e2e_tester_fail.sh; на master wakeup не приходит никогда.
            status = "In Progress";
            verdict = "Статус: fail (мок, #2687) — возврат на доработку";
            channel = Some("test");
        } else if stage == "dev" && v == "dev:hold" {
            // строка остаётся в In Progress без единого поста: дев
            // отработал ход, вердикт не двигает статус — стенд
            // повторного входа тестера (#1607): между двумя ручными
            // переключениями статуса мок-акторы молчат.
            silent_hold = true;
        }
    }
    AgentVerdict {
        stage,
        status,
        verdict,
        silent_hold,
        channel,
    }
}

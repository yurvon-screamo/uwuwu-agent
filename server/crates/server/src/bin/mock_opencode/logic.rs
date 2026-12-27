use super::*;

/// Стадия по спавн-промпту → канон-переход, который делает «агент» этой
/// стадии. Маркеры — импорт из источника (STAGE_PROMPTS spawn_prompt):
/// правка промпта константой доезжает сюда автоматически.
/// Возвращает (ключ стадии, статус-цель, вердикт-строка).
pub(crate) fn stage_action_of_prompt(
    prompt: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    use uwuwu_usecase::STAGE_PROMPTS;
    let slot_stage = STAGE_PROMPTS
        .iter()
        .find(|(_, m)| prompt.contains(m))
        .map(|(slot, _)| *slot);
    // Мастер-пара fast-строк (uwuwu#3258): маркеры промптов пары — дев
    // ведёт рабочий список батча в Result review (и ставит PR-ячейку),
    // ревьювер — свой список в Review с вердиктом approve.
    if prompt.contains(uwuwu_usecase::FAST_PAIR_DEV_MARKER) {
        return Some(("fast-dev", "Result review", "батч сделан (мок)"));
    }
    if prompt.contains(uwuwu_usecase::FAST_PAIR_REVIEW_MARKER) {
        return Some(("fast-review", "Review", "ревью батча: approve (мок)"));
    }
    // (стадия, статус-цель, вердикт-строка для коммента)
    Some(match slot_stage {
        Some(uwuwu_domain::Slot::Design) => {
            ("design", "Plan review", "план собран, на ревью (мок)")
        }
        Some(uwuwu_domain::Slot::PlanReview) => ("plan", "In Progress", "план approve (мок)"),
        Some(uwuwu_domain::Slot::Dev) => ("dev", "Result review", "реализация завершена (мок)"),
        Some(uwuwu_domain::Slot::ResultReview) => ("result", "Testing", "ревью approve (мок)"),
        // дефолт стенда: pass с тест-коммитами → ревью тестирования (#1413)
        Some(uwuwu_domain::Slot::Test) => (
            "test",
            "Testing review",
            "тест pass, есть тест-коммиты (мок)",
        ),
        Some(uwuwu_domain::Slot::TestReview) => {
            ("test-review", "Review", "тест-ревью: чисто (мок)")
        }
        // wakeup/крон/дример/прочее: без перехода статуса
        _ => ("other", "", "сводка (мок)"),
    })
}

/// Сценарный вердикт ревью-стадии из MOCK_VERDICTS (очередь
/// «stage:verdict» через «;», напр. «plan:request_changes;result:approve»).
/// Расходуется по порядку; пустая очередь/нет записи — дефолт (approve).
/// request_changes: plan → Design (возврат на утряску), result →
/// In Progress (на доработку) — кейс ре-энтри (инцидент #1046).
pub(crate) fn scripted_verdict(verdicts: &Mutex<Vec<String>>, stage: &str) -> Option<String> {
    let mut q = verdicts.lock().expect("verdicts");
    let prefix = format!("{stage}:");
    let pos = q.iter().position(|v| v.starts_with(&prefix))?;
    Some(q.remove(pos))
}

/// Действие «агента» при wakeup по ТЕКУЩЕМУ СТАТУСУ строки (стадию из
/// промпта не извлечь — wakeup-промпт общий). Дев дорабатывает и ведёт
/// на ревью, ревью-стадии подтверждают, тест проходит. Статусы с доски
/// резолвятся доменно (parse_status — канон и легаси до rename #1383).
pub(crate) fn action_for_status(status: &str) -> (&'static str, &'static str) {
    use uwuwu_usecase::parse_status;
    match parse_status(status) {
        uwuwu_domain::Status::Design => ("Plan review", "план доработан (мок)"),
        uwuwu_domain::Status::InProgress => ("Result review", "доработка завершена (мок)"),
        uwuwu_domain::Status::ReviewResult => ("Testing", "ревью approve (мок)"),
        // дефолт стенда: pass с тест-коммитами → ревью тестирования (#1413)
        uwuwu_domain::Status::Testing => ("Testing review", "тест pass, есть тест-коммиты (мок)"),
        uwuwu_domain::Status::ReviewTesting => ("Review", "тест-ревью approve (мок)"),
        uwuwu_domain::Status::ReviewPlan => ("In Progress", "план approve (мок)"),
        _ => ("", "сводка (мок)"),
    }
}

/// Номер задачи из title сессии («#42 …»).
pub(crate) fn task_number_of(title: &str) -> Option<u64> {
    title
        .strip_prefix('#')?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Номера строк волн аналитики из промпта (строки списка «- #N «…»»).
pub(crate) fn wave_numbers(prompt: &str) -> Vec<u64> {
    prompt
        .lines()
        .filter_map(|l| {
            let l = l.trim().strip_prefix("- #")?;
            l.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
        })
        .collect()
}

/// Рабочий список промпта пары (uwuwu#3258): строки «- #N» первого
/// блока списка после заголовка секции — контекстные списки промпт
/// (одобренные, запаркованные) идут позже и не парсятся.
pub(crate) fn fast_pair_rows(prompt: &str, header: &str) -> Vec<u64> {
    let rest = prompt.split_once(header).map(|(_, r)| r).unwrap_or("");
    let after_header = rest.split_once('\n').map(|(_, r)| r).unwrap_or("");
    after_header
        .lines()
        .take_while(|l| l.starts_with("- #"))
        .filter_map(|l| {
            l.trim()
                .strip_prefix("- #")?
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

/// Контекст MCP-вызовов мока: группирует базу, токен и проект одного вызова,
/// чтобы хелперы «агента» не несли каждую строку отдельным параметром.
pub(crate) struct McpCtx {
    pub(crate) base: String,
    pub(crate) token: String,
    pub(crate) project: String,
    /// #2682: фаза 5 стенда гоняет мока фабричным клиентом — посты
    /// обязаны нести `session` своей сессии, иначе сервер их отклоняет.
    /// Остальные фазы флаг не ставят (штампы прежние).
    pub(crate) with_session: bool,
}

/// Флаг фабричного мока из env процесса (#2682 стенд, фаза 5).
pub(crate) fn mcp_with_session() -> bool {
    std::env::var("MOCK_MCP_WITH_SESSION").is_ok_and(|v| v == "1")
}

impl McpCtx {
    pub(crate) fn project_of(&self, mut args: Value) -> Value {
        if !self.project.is_empty() {
            args["project"] = Value::String(self.project.clone());
        }
        args
    }

    /// Добавить `session` своей сессии в аргументы поста, когда мок
    /// идёт фабричным клиентом (#2682).
    pub(crate) fn session_of(&self, session_id: &str, mut args: Value) -> Value {
        if self.with_session {
            args["session"] = Value::String(session_id.to_string());
        }
        args
    }
}

/// MCP-вызов uwuwu-server (tools/call). Ошибки — в лог, не роняют мок.
/// Токен: MOCK_MCP_TOKEN_FILE (перечитывается на каждый вызов —
/// shell-стенды обновляют файл после рестарта сервера, #2318)
/// перекрывает параметр; нет файла/пуст — параметр как раньше.
pub(crate) async fn mcp_call(base: &str, token: &str, tool: &str, args: Value) -> String {
    let file_token = std::env::var("MOCK_MCP_TOKEN_FILE").ok().and_then(|path| {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });
    let token = file_token.as_deref().unwrap_or(token);
    let client = reqwest::Client::new();
    let mut req = client
        .post(format!("{base}/mcp"))
        .timeout(Duration::from_secs(45))
        .json(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": args }
        }));
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            // JSON-RPC ошибки живут в теле при HTTP 200 — логируем результат
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            let is_err = body["result"]["isError"].as_bool().unwrap_or(false);
            let text = body["result"]["content"][0]["text"].as_str().unwrap_or("");
            if is_err {
                tracing::warn!(event = "mock.mcp_rejected", tool, %status, reply = %text,
                    "uwuwu отклонил вызов");
            } else {
                tracing::info!(event = "mock.mcp_call", tool, %status, reply = %text,
                    "→ uwuwu");
            }
            text.to_string()
        }
        Err(e) => {
            tracing::warn!(event = "mock.mcp_failed", tool, error = %e, "uwuwu недоступен");
            String::new()
        }
    }
}

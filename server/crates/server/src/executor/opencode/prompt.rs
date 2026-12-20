use super::parse::{assistant_model, assistant_turn_error, turn_probe_of};
use super::*;

/// Глубина скана пробы хода (#2793): константа адаптера, не
/// `poll_limit`=5 — поверх ошибки в эпизоде лежат user-записи мягких
/// пингов, wakeup-промптов и коммента-причины.
const TURN_PROBE_LIMIT: usize = 25;

impl OpencodeClient {
    pub(super) async fn prompt_op(&self, session: &str, text: &str) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}/prompt"),
                reqwest::Method::POST,
                Some(json!({ "text": text })),
            )
            .await?;
        Self::check_session(status, &format!("prompt {session}"))
    }

    /// Slash-команда сессии. POST /command синхронен (проба #1526): ответ
    /// после полного завершения shell-блока, поэтому per-request таймаут
    /// = budget_ms от юзкейса (батч env-gc — 15 мин); общий клиентский
    /// таймаут не трогается — зависшие GET/промпты других контуров
    /// остаются на 20с.
    pub(super) async fn run_command_op(
        &self,
        session: &str,
        name: &str,
        args: &str,
        budget_ms: u64,
    ) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                Some(budget_ms),
                &format!("/session/{session}/command"),
                reqwest::Method::POST,
                Some(json!({ "name": name, "text": args })),
            )
            .await?;
        Self::check(status, &format!("command {session}/{name}"))
    }

    /// Форма хвоста сверена живой пробой опенкода 2.3.0 (задача #1150):
    /// сообщения несут `type` («user»|«assistant»|…), у ассистента —
    /// `content[].text`, `finish` и `time.created`; лимит 5 — в хвосте
    /// могут висеть служебные события (idle) поверх ответа.
    pub(super) async fn last_assistant_reply_op(
        &self,
        session: &str,
    ) -> UsecaseResult<Option<AssistantReply>> {
        let (status, resp) = self
            .call(
                None,
                &format!(
                    "/session/{session}/message?limit={}&order=desc",
                    uwuwu_usecase::runtime_values::poll_limit()
                ),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        let msgs = message_array(&resp);
        // Самый свежий СОДЕРЖАТЕЛЬНЫЙ блок журнала (order=desc): служебные
        // события поверх финального ответа (#1150: «в хвосте могут висеть
        // idle») не делают завершённую сессию busy — пропускаем их
        let latest_is_assistant = msgs
            .map(|m| latest_meaningful_is_assistant(m))
            .unwrap_or(false);
        let Some(msg) = msgs.and_then(|m| m.iter().find(|m| m["type"] == "assistant")) else {
            return Ok(None);
        };
        let text: Vec<&str> = msg["content"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter(|p| p["type"] == "text")
                    .filter_map(|p| p["text"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(AssistantReply {
            created_ms: msg["time"]["created"].as_u64().unwrap_or_default(),
            text: text.join("\n"),
            finished: msg["finish"].as_str().is_some(),
            is_latest: latest_is_assistant,
            finish: msg["finish"].as_str().map(String::from),
            model: assistant_model(msg),
            error: assistant_turn_error(msg),
        }))
    }

    /// Проба терминального хода (#2793): скан хвоста desc одним GET с
    /// лимитом пробы `TURN_PROBE_LIMIT`; разбор — `turn_probe_of`.
    /// Терминальной записи в окне нет — `error: None` внутри пробы
    /// (парковка как прежде — честный остаток границы скана).
    pub(super) async fn last_turn_probe_op(
        &self,
        session: &str,
    ) -> UsecaseResult<Option<TurnProbe>> {
        let (status, resp) = self
            .call(
                None,
                &format!("/session/{session}/message?limit={TURN_PROBE_LIMIT}&order=desc"),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        Ok(message_array(&resp).map(|msgs| turn_probe_of(msgs)))
    }

    /// Прямой shell без LLM-поворота (#1526: вырезаем slash-команду
    /// task-env-gc — её user-сообщение «ENV-GC … / Служебная команда…»
    /// плодило мусорные сессии в листинге исполнителя и жгло поворот на
    /// проход). POST /session/:id/shell синхронен (204 после завершения
    /// shell-блока), per-request таймаут = budget_ms; итог — из хвоста
    /// ленты: первое завершённое shell-сообщение своей команды.
    /// None — за бюджет завершённого shell-сообщения нет. Err наружу не
    /// выходит: транспортные сбои ретраятся внутри до дедлайна.
    pub(super) async fn run_shell_op(
        &self,
        session: &str,
        command: &str,
        budget_ms: u64,
    ) -> UsecaseResult<Option<String>> {
        let (status, _) = self
            .call(
                Some(budget_ms),
                &format!("/session/{session}/shell"),
                reqwest::Method::POST,
                Some(json!({ "command": command })),
            )
            .await?;
        Self::check(status, &format!("shell {session}"))?;
        let started = std::time::Instant::now();
        loop {
            match self.last_shell_output_op(session, command).await {
                Ok(Some(text)) => return Ok(Some(text)),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(
                        event = "env.shell_poll_retry",
                        session,
                        error = %e,
                        "Опрос ленты упал — ретрай до дедлайна"
                    );
                }
            }
            if started.elapsed().as_millis() as u64 >= budget_ms {
                return Ok(None);
            }
            tokio::time::sleep(std::time::Duration::from_millis(
                uwuwu_usecase::runtime_values::user_msg_poll_ms(),
            ))
            .await;
        }
    }

    /// Вывод завершённого shell-сообщения своей команды из хвоста ленты;
    /// None — такого сообщения нет (ещё в полёте / чужое). Форма живого
    /// носителя (opencode 2.3.2, живая проба #1526): type shell несёт
    /// command/status/output.output; user-сообщений команда не создаёт.
    pub(super) async fn last_shell_output_op(
        &self,
        session: &str,
        command: &str,
    ) -> UsecaseResult<Option<String>> {
        let (status, resp) = self
            .call(
                None,
                &format!(
                    "/session/{session}/message?limit={}&order=desc",
                    uwuwu_usecase::runtime_values::list_limit()
                ),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        Ok(
            message_array(&resp)
                .and_then(|msgs| msgs.iter().find_map(|m| shell_output(m, command))),
        )
    }
}

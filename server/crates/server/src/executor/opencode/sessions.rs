use super::*;

impl OpencodeClient {
    pub(super) async fn create_session_op(&self, spec: &SessionSpec) -> UsecaseResult<String> {
        let body = create_session_body(spec);
        let (status, resp) = self
            .call(None, "/session", reqwest::Method::POST, Some(body))
            .await?;
        Self::check(status, "create_session")?;
        let id = resp["data"]["id"]
            .as_str()
            .or(resp["id"].as_str())
            .unwrap_or_default()
            .to_string();
        if id.is_empty() {
            return Err(UsecaseError::Session("create_session: пустой id".into()));
        }
        Ok(id)
    }

    pub(super) async fn delete_session_op(&self, session: &str) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}"),
                reqwest::Method::DELETE,
                None,
            )
            .await?;
        // 404 = уже нет — идемпотентно ок
        if status.is_success() || status.as_u16() == 404 {
            self.session_docs
                .lock()
                .expect("session_docs")
                .remove(session);
            Ok(())
        } else {
            Err(UsecaseError::Session(format!(
                "delete {session}: HTTP {status}"
            )))
        }
    }

    pub(super) async fn abort_session_op(&self, session: &str) -> UsecaseResult<()> {
        // Остановка хода для преемпшена (#1259). Живая проба бинаря
        // 2.3.0 (18.11, throwaway serve): POST /session/:id/abort даёт
        // 404 при живом ходе (тихий no-op недопустим), рабочий путь —
        // interrupt: ход остановлен, busy снят. Фоллбек abort→interrupt
        // покрывает обе раскладки билдов; 404 на interrupt = сессия уже
        // погашена между сканом и абортом (идемпотентно), прочие
        // неуспехи → Err: преемпшен остаётся held, ретрай следующим
        // тиком. Источник факта — живая проба 18.11 (задача #1259);
        // санкция владельца на выбор пути запрошена в треде задачи и на
        // момент коммита не дана — при «чистый interrupt» фоллбек
        // снимается (две строки).
        if let Ok((status, _)) = self
            .call(
                None,
                &format!("/session/{session}/abort"),
                reqwest::Method::POST,
                None,
            )
            .await
        {
            if status.is_success() {
                return Ok(());
            }
        }
        match self
            .call(
                None,
                &format!("/session/{session}/interrupt"),
                reqwest::Method::POST,
                None,
            )
            .await
        {
            Ok((status, _)) if status.is_success() => Ok(()),
            Ok((status, _)) if status.as_u16() == 404 => Ok(()),
            Ok((status, _)) => Err(UsecaseError::Session(format!(
                "abort {session}: HTTP {status}"
            ))),
            Err(e) => Err(e),
        }
    }

    pub(super) async fn list_sessions_op(&self) -> UsecaseResult<Vec<SessionInfo>> {
        // Пагинация (#1163 ревью Common-1): список пагинирован newest-first —
        // слепая зона «новейших-100» прятала ходы в полёте с тишиной
        // провайдера (#1150: 72 мин без движения time.updated) от second
        // source и env-гарда: churn спавнов кладёт новые сессии наверх.
        // uwuwu#1726: лимиты страниц списка сессий — [executor] session_page_limit (#2318 S1)
        // и session_max_pages, не константы в коде.
        let page_limit = uwuwu_usecase::runtime_values::session_page_limit();
        let max_pages = uwuwu_usecase::runtime_values::session_max_pages();
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..max_pages {
            let mut url = format!("/session?limit={page_limit}");
            if let Some(c) = &cursor {
                url.push_str(&format!("&cursor={c}"));
            }
            let (status, resp) = self.call(None, &url, reqwest::Method::GET, None).await?;
            Self::check(status, "list sessions")?;
            let (page, next) = parse_session_page(&resp, page_limit);
            out.extend(page);
            let Some(next) = next else {
                return Ok(out);
            };
            cursor = Some(next);
        }
        Err(UsecaseError::Session(format!(
            "list sessions: пагинация не сошлась за {} страниц — список искажён, тик пропустит",
            max_pages
        )))
    }
}

/// Тело POST /session из спека. Контракт моделей (#1154): модель —
/// карта сервера, кладётся в тело всегда (body.model перекрывает деф
/// агента — деф-файлы моделей не несут; решение владельца 17.11).
pub(crate) fn create_session_body(spec: &SessionSpec) -> Value {
    let mut body = json!({
        "title": spec.title.chars().take(64).collect::<String>(),
        "location": { "directory": spec.directory },
    });
    if let Some(name) = &spec.custom_agent {
        // именованный агент опенкода (agents/<name>.md в cwd):
        // боты с fm agent — методичка вшита системой (#349)
        body["agent"] = json!(name);
    } else {
        match &spec.agent {
            uwuwu_domain::AgentSlot::Role(agent) => {
                body["agent"] = json!(uwuwu_usecase::agent_name(*agent));
            }
            uwuwu_domain::AgentSlot::Default => {}
        }
    }
    let mut m = json!({ "providerID": spec.model.provider(), "id": spec.model.id() });
    if let Some(v) = &spec.variant {
        m["variant"] = json!(v);
    }
    body["model"] = m;
    body
}

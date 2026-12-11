use super::*;

impl OpencodeClient {
    /// Пин агента слота (#1300): `POST /session/:id/agent` — живая проба
    /// 2.3.2 (throwaway serve): 204, session.agent персистится туда-обратно.
    pub(super) async fn switch_agent_op(
        &self,
        session: &str,
        agent: uwuwu_domain::Agent,
    ) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}/agent"),
                reqwest::Method::POST,
                Some(json!({ "agent": uwuwu_usecase::agent_name(agent) })),
            )
            .await?;
        // 404 = сессия умерла между liveness-пробой и пином — честный
        // классифицированный Err (#1288): seen не пишется, маршрутизация
        // потери на тике
        Self::check_session(status, &format!("switch agent {session}"))
    }

    /// Актуализация модели живой сессии по текущей карте (#1923): живая
    /// проба 2.4.4 — GET /session/:id несёт Session.Info.model, POST
    /// /session/:id/model меняет модель со следующего model call (204).
    /// Совпадающая модель — без POST: opencode пишет модель в ленту
    /// model-switched, лишний переход сдвигал бы активность wakeup-логики.
    pub(super) async fn switch_model_op(
        &self,
        session: &str,
        model: uwuwu_domain::SpawnModel,
    ) -> UsecaseResult<bool> {
        // Документ liveness-пробы этого тика уже содержит модель — второй
        // GET не нужен (ревью Low-2). Кэш живёт SESSION_DOC_TTL и сбрасы-
        // вается успешной сменой, поэтому сравнение всегда свежее.
        let cached = self
            .session_docs
            .lock()
            .expect("session_docs")
            .get(session)
            .filter(|(at, _)| at.elapsed() <= SESSION_DOC_TTL)
            .map(|(_, doc)| doc.clone());
        let resp = match cached {
            Some(doc) => doc,
            None => {
                let (status, resp) = self
                    .call(
                        None,
                        &format!("/session/{session}"),
                        reqwest::Method::GET,
                        None,
                    )
                    .await?;
                Self::check_session(status, &format!("switch model probe {session}"))?;
                resp
            }
        };
        // Обе формы ответа живы: прод кладёт сессию в data (openapi 2.4),
        // мок-харнесс отвечает голым объектом (как create_session).
        let current = if resp["data"]["model"].is_null() {
            &resp["model"]
        } else {
            &resp["data"]["model"]
        };
        // Живая проба 2.4.4: модель без variant нормализуется opencode в
        // "default" и в GET /session, и после POST без варианта. Сравниваем
        // эффективные значения, иначе карта без #variant шлёт POST каждый
        // тик и сдвигает активность ленты (ревью Common-1).
        let same = current["providerID"].as_str() == Some(model.model.provider())
            && current["id"].as_str() == Some(model.model.id())
            && current["variant"].as_str().unwrap_or("default")
                == model.variant.as_deref().unwrap_or("default");
        if same {
            return Ok(false);
        }
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}/model"),
                reqwest::Method::POST,
                Some(switch_model_body(&model)),
            )
            .await?;
        // 404 между liveness-пробой и сменой — честный SessionNotFound:
        // seen-маркер не пишется, доставка ретраится тиком (#1288).
        Self::check_session(status, &format!("switch model {session}"))?;
        self.session_docs
            .lock()
            .expect("session_docs")
            .remove(session);
        Ok(true)
    }

    /// Лимит окна контекста модели из каталога исполнителя GET /model
    /// (клиент клеит /api — строгий pathname-тест стережёт двойной
    /// префикс, живой урок ADR-082). Кэш per-client: Ok(None)
    /// перманентного отсутствия кэшируется навсегда, Err (transport/
    /// HTTP) — не кэшируется.
    pub(super) async fn model_context_limit_op(
        &self,
        model: &ModelRef,
    ) -> UsecaseResult<Option<u64>> {
        let key = format!("{}/{}", model.provider(), model.id());
        if let Some(cached) = self.model_limits.lock().expect("limits lock").get(&key) {
            return Ok(*cached);
        }
        let (status, resp) = self
            .call(None, "/model", reqwest::Method::GET, None)
            .await?;
        Self::check(status, "model catalog")?;
        let empty = Vec::new();
        let items = resp
            .as_array()
            .or_else(|| resp["data"].as_array())
            .unwrap_or(&empty);
        let mut resolved = None;
        for item in items {
            if item["providerID"] == json!(model.provider()) && item["modelID"] == json!(model.id())
            {
                resolved = item["limit"]["context"].as_u64().filter(|v| *v > 0);
                break;
            }
        }
        self.model_limits
            .lock()
            .expect("limits lock")
            .insert(key, resolved);
        Ok(resolved)
    }
}

/// Тело POST /session/:id/model (#1923): та же модель, что кладётся в
/// спавн, — provider/id и variant из карты сервера.
pub(crate) fn switch_model_body(model: &uwuwu_domain::SpawnModel) -> Value {
    let mut m = json!({
        "providerID": model.model.provider(),
        "id": model.model.id(),
    });
    if let Some(variant) = &model.variant {
        m["variant"] = json!(variant);
    }
    json!({ "model": m })
}

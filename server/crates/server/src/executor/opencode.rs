//! opencode-исполнитель: REST-клиент, реализация AgentSessionGateway.
//! Endpoints сверены с openapi опенкода 2.4.2 (перепроверка #1779: было
//! 2.3.0, изменений потребляемых поверхностей нет).

use serde_json::{json, Value};
use std::time::{Duration, Instant};
use uwuwu_domain::ModelRef;
use uwuwu_usecase::{
    AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec, TurnProbe,
};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

// Пауза опроса ленты сессии — константа user_msg_poll_ms (uwuwu#1798, #2318 S1; #2475 — код, не конфиг).

pub struct OpencodeClient {
    base: String,
    password: String,
    http: reqwest::Client,
    /// Кэш лимитов окна контекста из каталога моделей (#1221, ADR-082):
    /// ключ `provider/id`. None кэшируется НАВСЕГДА — перманентное
    /// отсутствие модели/лимита в каталоге; transient-сбой каталога
    /// (Err) не кэшируется — ретрай следующим тиком (фиксация ревью
    /// круга 1 ADR-082).
    model_limits: std::sync::Mutex<std::collections::HashMap<String, Option<u64>>>,
    /// Тело GET /session от liveness-пробы (#1923 ревью Low-2): тот же
    /// документ нужен switch_model для сверки модели. Короткий TTL — только
    /// внутри одного тика: не шлём второй GET и не создаём лишнее окно 404
    /// между liveness и сменой. Смена модели запись инвалидирует.
    session_docs: std::sync::Mutex<std::collections::HashMap<String, (Instant, Value)>>,
    surface_ctx: Option<mcp_surface::SurfaceCtx>,
}
/// Возраст документа liveness-пробы, в течение которого он годится для
/// сверки модели в том же тике (poll_sec конфига — минуты).
const SESSION_DOC_TTL: Duration = Duration::from_secs(2);
mod export;
mod fast_pair;
mod gateway;
mod liveness;
mod mcp;
mod mcp_surface;
mod parse;
mod prompt;
mod sessions;
mod switch;
#[cfg(test)]
pub(crate) use liveness::liveness_of_status;
pub(crate) use liveness::{html_gate_response, transport_error_kind, transport_error_source};
#[cfg(test)]
pub(crate) use parse::session_busy;
pub(crate) use parse::{
    export_info, export_page, latest_meaningful_is_assistant, message_activity_ms, message_array,
    newest_assistant_tokens, parse_session_page, push_export_items, shell_output, unwrap_export,
};
#[cfg(test)]
pub(crate) use sessions::create_session_body;
#[cfg(test)]
pub(crate) use switch::switch_model_body;
impl OpencodeClient {
    /// gate_cookie — значение Cookie-хедера целиком (oc_gate=...):
    /// потребляется в дефолтные хедеры клиента, полем не хранится.
    pub fn new(base: String, password: String, gate_cookie: Option<String>) -> Self {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(cookie) = &gate_cookie {
            let value = reqwest::header::HeaderValue::from_str(cookie).expect("gate cookie: ascii");
            headers.insert(reqwest::header::COOKIE, value);
        }
        Self {
            base: base.trim_end_matches('/').to_string(),
            password,
            http: reqwest::Client::builder()
                .default_headers(headers)
                .timeout(Duration::from_secs(
                    uwuwu_usecase::runtime_values::gate_http_timeout_secs(),
                ))
                .build()
                .expect("reqwest client"),
            model_limits: std::sync::Mutex::new(std::collections::HashMap::new()),
            session_docs: std::sync::Mutex::new(std::collections::HashMap::new()),
            surface_ctx: None,
        }
    }

    /// call: маршруты клиента. Бюджет (Option<u64>) — per-request таймаут
    /// в миллисекундах, переопределяет общий клиентский на этот запрос:
    /// синхронные команды env-gc (#1526) несут бюджет прохода — ответ
    /// приходит после полного завершения shell-блока; None — общий
    /// клиентский таймаут. Литерал пути живёт на сайте вызова — канарейка
    /// route-пина (#1329) сверяет их с манифестом мока.
    async fn call(
        &self,
        budget_ms: Option<u64>,
        path: &str,
        method: reqwest::Method,
        body: Option<Value>,
    ) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        let mut req = self
            .http
            .request(method, format!("{}/api{path}", self.base))
            .basic_auth("opencode", Some(&self.password));
        if let Some(ms) = budget_ms {
            req = req.timeout(std::time::Duration::from_millis(ms));
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.map_err(|e| {
            tracing::warn!(
                event = "executor.transport_failed",
                base = %self.base,
                path = %path,
                error_kind = transport_error_kind(&e),
                error_source = %transport_error_source(&e),
                "Транспортный отказ исполнителя до HTTP-ответа"
            );
            UsecaseError::ExecutorTransport(format!("{path}: {e}"))
        })?;
        let status = resp.status();
        // content-type в owned-строку до text() (он потребляет resp)
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = resp.text().await.map_err(|e| {
            // Обрыв посередине ответа — тот же транспортный класс, что и
            // отказ до HTTP-ответа (#1980): мутация могла примениться.
            tracing::warn!(
                event = "executor.transport_failed",
                base = %self.base,
                path = %path,
                error_kind = transport_error_kind(&e),
                error_source = %transport_error_source(&e),
                "Обрыв чтения тела ответа исполнителя"
            );
            UsecaseError::ExecutorTransport(format!("body {path}: {e}"))
        })?;
        // HTML-ответ гейта (без-cookie заглушка «Войти») — отказ пробы,
        // не данные: молчаливый Null здесь давал Ok(пусто) в списке
        // сессий, ложный Alive/Dead в liveness и «успешную» недоставку
        // промптов с записью seen-маркера (потеря комментов) — #1160
        if html_gate_response(content_type.as_deref(), &text) {
            return Err(UsecaseError::Session(format!(
                "gate HTML-заглушка на {path} (без-cookie ответ гейта?)"
            )));
        }
        let value = if text.trim().is_empty() {
            Value::Null
        } else {
            match serde_json::from_str(&text) {
                Ok(v) => v,
                // Непустое не-JSON тело с успех-статусом (#3019): Null молчом
                // читался бы как «пустая страница» — след в логе с формой тела.
                Err(_) => {
                    // Тело в лог не пишется (ревью #3019, Low): в нём могут быть
                    // данные сессии — только форма.
                    let starts_with_json = text.starts_with(['{', '[']);
                    tracing::warn!(
                        event = "executor.non_json_body",
                        path,
                        status = status.as_u16(),
                        bytes = text.len(),
                        content_type = content_type.as_deref().unwrap_or(""),
                        starts_with_json,
                        "Исполнитель ответил успех-статусом не-JSON телом — прочитано как Null"
                    );
                    Value::Null
                }
            }
        };
        Ok((status, value))
    }

    fn check(status: reqwest::StatusCode, what: &str) -> UsecaseResult<()> {
        if status.is_success() {
            Ok(())
        } else {
            Err(UsecaseError::Session(format!("{what}: HTTP {status}")))
        }
    }

    /// Классификация session-scoped доставки (#1288): 404/400 — dead-session
    /// (та же карта статусов, что `liveness_of_status`), прочие неуспехи —
    /// временный класс. Финальность видна в типе, текст несёт класс агенту
    /// (gherr-стиль ADR-110).
    fn check_session(status: reqwest::StatusCode, what: &str) -> UsecaseResult<()> {
        if status.is_success() {
            return Ok(());
        }
        let detail = format!("{what}: HTTP {status}");
        if status.as_u16() == 404 || status.as_u16() == 400 {
            Err(UsecaseError::SessionNotFound(detail))
        } else {
            Err(UsecaseError::Session(detail))
        }
    }

    /// Классификация страницы листинга сборки (#2562, живая проба
    /// флота 2.5.1): отсутствующая сессия — HTTP 404
    /// (SessionNotFoundError, typed), а параметрический отказ
    /// листинга (потолок limit, order с курсором) — HTTP 400
    /// (InvalidRequestError/InvalidCursorError): громкий Session.
    /// 400 страницы в typed дал бы вееру ложный session_gone.
    fn check_page(status: reqwest::StatusCode, what: &str) -> UsecaseResult<()> {
        if status.is_success() {
            return Ok(());
        }
        let detail = format!("{what}: HTTP {status}");
        if status.as_u16() == 404 {
            Err(UsecaseError::SessionNotFound(detail))
        } else {
            Err(UsecaseError::Session(detail))
        }
    }
}

#[cfg(test)]
#[path = "opencode_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "gate_timeout_pin_tests.rs"]
mod gate_timeout_pin;

#[cfg(test)]
#[path = "opencode/turn_probe_live_tails_tests.rs"]
mod turn_probe_live_tails;

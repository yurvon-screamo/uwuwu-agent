//! MCP presentation: streamable HTTP (JSON-RPC) на POST /mcp.
//! Stateless-сервер: GET/DELETE → 405 (спека допускает), сессий нет —
//! клиенты обязаны это переваривать. Auth — только OAuth-токен
//! (#1814; статичный bearer снесён #2318).

use crate::api::tools::ToolHub;
use crate::api::OauthGate;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};
use std::sync::Arc;

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Потолок тела MCP-запроса: blob_put гонит файл base64-строкой в JSON-RPC
/// (20 MiB → ~28 MiB тело) — дефолт axum (2 MiB) отрезал бы молча (#1292).
/// Цена осознана: потолок общий для всех MCP-запросов; тяжёлые тела ездят
/// только через blob_put (контекст памяти — #1294).
pub const BODY_LIMIT_BYTES: usize = 32 * 1024 * 1024;

pub struct McpState {
    pub tools: Arc<ToolHub>,
    /// OAuth-гейт (#1814): единственный путь авторизации (#2318).
    /// None — секция [oauth] отсутствует: fail-closed 401 на каждый
    /// запрос, тихого обхода нет.
    pub oauth: Option<Arc<super::OauthGate>>,
}

pub fn router(state: Arc<McpState>) -> Router {
    Router::new()
        .route("/mcp", post(handle).get(reject).delete(reject))
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .with_state(state)
}

async fn reject() -> impl IntoResponse {
    (StatusCode::METHOD_NOT_ALLOWED, "stateless MCP: POST only")
}

/// OAuth-ветка гейта (#1814): вызывается только при включённом OAuth.
async fn oauth_deny(gate: &OauthGate, token: &str) -> Option<Response> {
    let verdict = gate.authorize(token).await;
    tracing::debug!(
        event = "mcp.oauth",
        verdict = super::oauth::verdict_label(&verdict)
    );
    match verdict {
        super::OauthVerdict::Authorized => None,
        super::OauthVerdict::Unauthorized => Some(json_error_www_authenticate(
            None,
            -32000,
            "unauthorized",
            StatusCode::UNAUTHORIZED,
            &gate.unauthorized_header(),
        )),
        super::OauthVerdict::InsufficientScope => Some(json_error_www_authenticate(
            None,
            -32000,
            "insufficient_scope",
            StatusCode::FORBIDDEN,
            &gate.scope_header(),
        )),
    }
}

async fn handle(
    State(state): State<Arc<McpState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    // Только OAuth (#2318): гейт выключен — fail-closed 401.
    let token = auth.strip_prefix("Bearer ").unwrap_or_default();
    let Some(gate) = &state.oauth else {
        return json_error(None, -32000, "unauthorized");
    };
    if let Some(deny) = oauth_deny(gate, token).await {
        return deny;
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return json_error(None, -32700, &format!("parse error: {e}")),
    };
    // batch — обрабатываем только первое сообщение (задокументированное
    // упрощение stateless-сервера; клиенты шлют по одному сообщению)
    let msg = if msg.is_array() {
        match msg.as_array().and_then(|a| a.first()) {
            Some(first) => first.clone(),
            None => return json_error(None, -32600, "empty batch"),
        }
    } else {
        msg
    };
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or_default();
    if id.is_none() {
        // notification (initialized и пр.) — 202 без тела
        return (
            StatusCode::ACCEPTED,
            [(axum::http::header::CONTENT_TYPE, "text/plain")],
            "",
        )
            .into_response();
    }
    let result = match method {
        "initialize" => Some(initialize_result()),
        "tools/list" => Some(json!({ "tools": state.tools.descriptors() })),
        "tools/call" => match state.tools.call(&msg).await {
            Ok(content) => Some(json!({ "content": content, "isError": false })),
            Err(user_msg) => Some(json!({
                "content": [{ "type": "text", "text": user_msg }],
                "isError": true
            })),
        },
        "ping" => Some(json!({})),
        _ => None,
    };
    match result {
        Some(result) => json_ok(id, result),
        None => json_error(id, -32601, &format!("method not found: {method}")),
    }
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "uwuwu-server",
            "version": env!("CARGO_PKG_VERSION"),
        }
    })
}

fn json_ok(id: Option<Value>, result: Value) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
        ))
        .expect("static response")
}

fn json_error(id: Option<Value>, code: i64, message: &str) -> Response {
    Response::builder()
        .status(if code == -32000 {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::OK
        })
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
                .to_string(),
        ))
        .expect("static response")
}

/// OAuth-отказ (#1814): тот же JSON-RPC-конверт, плюс challenge
/// `WWW-Authenticate` с `resource_metadata` (RFC 9728 §5.1).
fn json_error_www_authenticate(
    id: Option<Value>,
    code: i64,
    message: &str,
    status: StatusCode,
    www_authenticate: &str,
) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("www-authenticate", www_authenticate)
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
                .to_string(),
        ))
        .expect("static response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::{
        blob_usecase, fm_hash, receipt_number, tool_hub, StubCronState, StubWiki,
    };
    use crate::mockhub::MemoryHub;
    use tower::ServiceExt;
    use uwuwu_usecase::TaskBoardRepo;

    async fn app_with_hub() -> (
        Router,
        Arc<MemoryHub>,
        String,
        crate::api::oauth::support::TmpDir,
    ) {
        let (gate, token, dir) = crate::api::test_support::oauth_gate_and_token().await;
        let (tools, memory) = tool_hub(
            Arc::new(StubWiki),
            blob_usecase(),
            Arc::new(StubCronState::default()),
        );
        let state = Arc::new(McpState {
            tools,
            oauth: Some(gate),
        });
        (router(state), memory, token, dir)
    }

    async fn app() -> (Router, String, crate::api::oauth::support::TmpDir) {
        let (app, _memory, token, dir) = app_with_hub().await;
        (app, token, dir)
    }

    /// Лимит тела отрезает на extractor'е: тело сверх BODY_LIMIT_BYTES —
    /// 413 до bearer/парсинга (дефолт 2 MiB отрезал бы blob_put молча, #1292).
    #[tokio::test]
    async fn oversized_body_is_rejected_with_413() {
        let (app, token, _dir) = app().await;
        let oversized = vec![b'x'; BODY_LIMIT_BYTES + 1];
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method(axum::http::Method::POST)
                    .uri("/mcp")
                    .header("authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::from(oversized))
                    .expect("request ok"),
            )
            .await
            .expect("service ok");
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    /// Тело в пределах лимита доходит до обработчика (OAuth-токен → 200
    /// от ping — значит лимит пропустил).
    #[tokio::test]
    async fn body_within_limit_passes_to_handler() {
        let (app, token, _dir) = app().await;
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.to_vec();
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method(axum::http::Method::POST)
                    .uri("/mcp")
                    .header("authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::from(body))
                    .expect("request ok"),
            )
            .await
            .expect("service ok");
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Приёмка #1572 на проводе — то, что видит живой MCP-клиент: мутация
    /// без контента (task_body без body) и с контентом в чужих параметрах
    /// (task_body_section find/replace — дословный инстанс tool-project #31)
    /// приезжают HTTP 200 без jsonrpc-ошибки, но с isError: true и текстом
    /// отказа (точная длина носителя, рецепт хода, перечень чужих ключей);
    /// носитель цел следующим чтением по тому же проводу и в самом хабе —
    /// оракул точный: body_hash fm-шапки не изменился, снимок хаба
    /// байт-в-байт (тест-ревью #1572 Low-1/3).
    #[tokio::test]
    async fn contentless_mutations_refuse_loudly_over_the_wire_and_carrier_survives() {
        let (app, memory, token, _dir) = app_with_hub().await;

        /// Один провод `tools/call` живёт в test_support (#1256, ревью
        /// тестов #1537) — здесь только токен стенда.
        async fn call_tool(
            app: &Router,
            token: &str,
            name: &str,
            args: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            crate::api::test_support::call_tool_wire(app, name, args, token).await
        }

        let body = "## Постановка\n\nДержатель массы тела — носитель не должен стереться.\n\n## Проверка\n\nНаполнитель пробы.\n";
        let (status, created) = call_tool(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: wire", "body": body }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            created.get("error").is_none(),
            "успешная мутация — не jsonrpc-ошибка: {created}"
        );
        assert_eq!(created["result"]["isError"], json!(false), "{created}");
        let created_text = created["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        let number = receipt_number(created_text);

        // Оракулы «носитель цел» снимаются до отказов: fm-hash по проводу
        // и байтовый снимок носителя в хабе — сверяются после (тест-ревью
        // #1572 Low-1: contains-маркеры не ловят тихую дописку/подмену).
        let (_, before) = call_tool(&app, &token, "task_get", json!({ "number": number })).await;
        let hash = fm_hash(
            before["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        );
        assert!(!hash.is_empty(), "fm-шапка card несёт body_hash: {before}");
        let carrier_before = memory
            .read_issue("Задачи uwuwu", number)
            .await
            .expect("read")
            .body;

        // Сценарий 1: task_body без body — громкий отказ в isError-конверте
        let (status, refused) =
            call_tool(&app, &token, "task_body", json!({ "number": number })).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            refused.get("error").is_none(),
            "отказ гарда — не jsonrpc-ошибка: {refused}"
        );
        assert_eq!(
            refused["result"]["isError"],
            json!(true),
            "isError-конверт: {refused}"
        );
        let err_text = refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(
            err_text.contains("write refused"),
            "природа отказа названа: {err_text}"
        );
        assert!(
            err_text.contains(&format!("{} bytes", carrier_before.len())),
            "точная длина текущего носителя в отказе — агент сверяет, что ничего не стёрто: {err_text}"
        );
        assert!(err_text.contains("task_get"), "рецепт чтения: {err_text}");
        assert!(
            err_text.contains("body: \"\""),
            "рецепт осознанной очистки: {err_text}"
        );

        // Сценарий 2: контент в чужих параметрах — отказ с перечнем до носителя
        let (status, unknown) = call_tool(
            &app,
            &token,
            "task_body_section",
            json!({
                "number": number,
                "section": "Проверка",
                "find": "x",
                "replace": "y",
                "base_hash": hash
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            unknown.get("error").is_none(),
            "отказ гарда — не jsonrpc-ошибка: {unknown}"
        );
        assert_eq!(
            unknown["result"]["isError"],
            json!(true),
            "isError-конверт: {unknown}"
        );
        let unknown_text = unknown["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(
            unknown_text.contains("find, replace"),
            "чужие ключи названы: {unknown_text}"
        );
        assert!(
            unknown_text.contains("the carrier is untouched"),
            "прямая фраза «носитель не тронут»: {unknown_text}"
        );

        // Носитель цел следующим чтением по тому же проводу и в самом хабе:
        // fm-hash не изменился (отказы — no-write), маркеры секций на месте
        let (_, intact) = call_tool(&app, &token, "task_get", json!({ "number": number })).await;
        let intact_text = intact["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert_eq!(
            fm_hash(intact_text),
            hash,
            "body_hash не изменился после отказов: {intact}"
        );
        assert!(
            intact_text.contains("Держатель массы тела"),
            "носитель цел: {intact_text}"
        );
        let stored = memory
            .read_issue("Задачи uwuwu", number)
            .await
            .expect("read")
            .body;
        assert_eq!(
            stored, carrier_before,
            "носитель в хабе байт-в-байт как до отказов"
        );
        assert!(
            stored.contains("Наполнитель пробы"),
            "носитель в хабе цел: {stored}"
        );
    }
}

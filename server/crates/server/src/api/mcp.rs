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
/// Современная ревизия MCP (#2313): per-request `_meta` вместо initialize.
pub const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";
/// Поддерживаемые ревизии в порядке спеки: modern первой.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 2] = [MODERN_PROTOCOL_VERSION, PROTOCOL_VERSION];

const META_PROTOCOL_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Era {
    Modern,
    Legacy,
}

/// Эра запроса (#2321): объявленная версия живёт только в `params._meta`
/// (полный ключ спеки; короткий `protocolVersion` — запасной вариант
/// клиентов). Без `_meta` запрос легаси независимо от заголовков.
fn declared_version(msg: &Value) -> Option<String> {
    let meta = msg.get("params")?.get("_meta")?;
    meta.get(META_PROTOCOL_VERSION_KEY)
        .or_else(|| meta.get("protocolVersion"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

fn era_of(msg: &Value) -> Result<Era, String> {
    match declared_version(msg).as_deref() {
        None | Some(PROTOCOL_VERSION) => Ok(Era::Legacy),
        Some(MODERN_PROTOCOL_VERSION) => Ok(Era::Modern),
        Some(other) => Err(other.to_string()),
    }
}

fn discover_result() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": SUPPORTED_PROTOCOL_VERSIONS,
        "capabilities": { "tools": { "listChanged": false } },
        "ttlMs": 0,
        "cacheScope": "private",
        "_meta": {
            "io.modelcontextprotocol/serverInfo": {
                "name": "uwuwu-server",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    })
}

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
/// Успех — снимок имени клиента для скоупа автора комментария (#2605).
async fn oauth_author(gate: &OauthGate, token: &str) -> Result<String, Box<Response>> {
    let verdict = gate.authorize(token).await;
    tracing::debug!(
        event = "mcp.oauth",
        verdict = super::oauth::verdict_label(&verdict)
    );
    match verdict {
        super::OauthVerdict::Authorized(name) => Ok(name),
        super::OauthVerdict::Unauthorized => Err(Box::new(json_error_www_authenticate(
            None,
            -32000,
            "unauthorized",
            StatusCode::UNAUTHORIZED,
            &gate.unauthorized_header(),
        ))),
        super::OauthVerdict::InsufficientScope => Err(Box::new(json_error_www_authenticate(
            None,
            -32000,
            "insufficient_scope",
            StatusCode::FORBIDDEN,
            &gate.scope_header(),
        ))),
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
    let oauth_author = match oauth_author(gate, token).await {
        Ok(name) => name,
        Err(deny) => return *deny,
    };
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
    let era = match era_gate(&msg, &headers, id.clone()) {
        Ok(era) => era,
        Err(response) => return *response,
    };
    // server/discover — bootstrap modern-эры: клиент вправе спросить
    // список версий до любого запроса; без _meta это не легаси-метод,
    // а проба, поэтому отвечаем modern-формой после гейтов выше.
    if method == "server/discover" {
        return json_ok(id, discover_result());
    }
    let modern = era == Era::Modern;
    // #2605: снимок OAuth-клиента доступен только комментирующим
    // путям внутри диспетча (таск-локал usecase), аргументами тула
    // не задаётся. #2682: рядом — признак фабричного клиента по
    // конфигу гейта; `session` прямым постом он обязателен.
    let factory_client = gate.is_factory_actor(&oauth_author);
    let result = uwuwu_usecase::scoped_comment_transport(
        &oauth_author,
        factory_client,
        dispatch(state.clone(), &msg, method, modern),
    )
    .await;
    match result {
        Some(result) => json_ok(id, result),
        None if modern => json_error_status(
            id,
            -32601,
            &format!("method not found: {method}"),
            StatusCode::NOT_FOUND,
        ),
        None => json_error(id, -32601, &format!("method not found: {method}")),
    }
}

/// Диспетч методов по эре (#2321): modern добавляет resultType
/// complete-ответам (tools/list — ещё кэширующие подсказки), легаси —
/// прежние тела байт-в-байт; initialize/ping в modern-эре отсутствуют.
async fn dispatch(state: Arc<McpState>, msg: &Value, method: &str, modern: bool) -> Option<Value> {
    match method {
        "initialize" if !modern => Some(initialize_result()),
        "tools/list" => {
            let mut result = json!({ "tools": state.tools.descriptors() });
            if modern {
                result["resultType"] = json!("complete");
                result["ttlMs"] = json!(0);
                result["cacheScope"] = json!("private");
            }
            Some(result)
        }
        "tools/call" => match state.tools.call(msg).await {
            Ok(content) => {
                let mut result = json!({ "content": content, "isError": false });
                if modern {
                    result["resultType"] = json!("complete");
                }
                Some(result)
            }
            Err(user_msg) => {
                let mut result = json!({
                    "content": [{ "type": "text", "text": user_msg }],
                    "isError": true
                });
                if modern {
                    result["resultType"] = json!("complete");
                }
                Some(result)
            }
        },
        "ping" if !modern => Some(json!({})),
        _ => None,
    }
}

/// Версионный гейт перед диспетчем (#2321): незнакомая объявленная
/// версия — UnsupportedProtocolVersionError (-32022, HTTP 400) на любой
/// метод; modern-запрос обязан зеркалить версию в заголовок
/// MCP-Protocol-Version (-32020 при расхождении). Легаси-трафик
/// заголовками не трогаем: без `_meta` запрос легаси независимо от них.
fn era_gate(msg: &Value, headers: &HeaderMap, id: Option<Value>) -> Result<Era, Box<Response>> {
    let era = era_of(msg).map_err(|requested| {
        Box::new(json_error_data(
            id.clone(),
            -32022,
            "Unsupported protocol version",
            Some(json!({
                "supported": SUPPORTED_PROTOCOL_VERSIONS,
                "requested": requested,
            })),
            StatusCode::BAD_REQUEST,
        ))
    })?;
    if era == Era::Modern {
        let header = headers
            .get("MCP-Protocol-Version")
            .and_then(|v| v.to_str().ok());
        if header != Some(MODERN_PROTOCOL_VERSION) {
            return Err(Box::new(json_error_data(
                id,
                -32020,
                "Header mismatch",
                Some(json!({
                    "expected": MODERN_PROTOCOL_VERSION,
                    "received": header,
                })),
                StatusCode::BAD_REQUEST,
            )));
        }
    }
    Ok(era)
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
    let status = if code == -32000 {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::OK
    };
    json_error_data(id, code, message, None, status)
}

fn json_error_status(id: Option<Value>, code: i64, message: &str, status: StatusCode) -> Response {
    json_error_data(id, code, message, None, status)
}

/// JSON-RPC ошибка с опциональным `data` (modern-эра #2321: тело
/// `-32022`/`-32020` несёт supported/requested) и явным HTTP-статусом:
/// спека Streamable HTTP требует 400/404 там, где легаси жил на 200.
fn json_error_data(
    id: Option<Value>,
    code: i64,
    message: &str,
    data: Option<Value>,
    status: StatusCode,
) -> Response {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string(),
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
    /// 413 до OAuth-гейта/парсинга (дефолт 2 MiB отрезал бы blob_put молча, #1292).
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

    async fn post_raw(
        app: &Router,
        token: &str,
        payload: Value,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let mut builder = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/mcp")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json");
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let response = app
            .clone()
            .oneshot(
                builder
                    .body(axum::body::Body::from(payload.to_string()))
                    .expect("request ok"),
            )
            .await
            .expect("service ok");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
            .await
            .expect("body ok");
        let msg: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("json ok")
        };
        (status, msg)
    }

    fn modern_meta() -> Value {
        json!({
            "_meta": {
                META_PROTOCOL_VERSION_KEY: MODERN_PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientInfo": { "name": "probe", "version": "1" }
            }
        })
    }

    /// Dual-era таблица (#2321): discover-форма, modern tools, явная
    /// легаси-версия и запросы без _meta на одном проводе.
    #[tokio::test]
    async fn dual_era_discover_and_modern_tools() {
        let (app, token, _dir) = app().await;

        // bootstrap без _meta — modern-форма целиком
        let (status, body) = post_raw(
            &app,
            &token,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {} }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let r = &body["result"];
        assert_eq!(r["resultType"], "complete");
        assert_eq!(r["ttlMs"], 0);
        assert_eq!(r["cacheScope"], "private");
        assert_eq!(
            r["supportedVersions"],
            json!([MODERN_PROTOCOL_VERSION, PROTOCOL_VERSION])
        );
        assert_eq!(r["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(
            r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "uwuwu-server"
        );

        // modern tools/list — те же подсказки
        let mut payload = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        payload["params"] = modern_meta();
        let (status, body) = post_raw(
            &app,
            &token,
            payload,
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resultType"], "complete");
        assert_eq!(body["result"]["ttlMs"], 0);
        assert_eq!(body["result"]["cacheScope"], "private");
        assert!(body["result"]["tools"].is_array());

        // modern tools/call — только resultType
        let mut payload = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "goal_list", "arguments": {} }
        });
        payload["params"]["_meta"] = modern_meta()["_meta"].clone();
        let (status, body) = post_raw(
            &app,
            &token,
            payload,
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resultType"], "complete");
        assert_eq!(body["result"]["isError"], json!(false), "{body}");
        assert!(body["result"]["ttlMs"].is_null());

        // явная легаси-версия в _meta — легаси-семантика без resultType
        let payload = json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/list",
            "params": { "_meta": { META_PROTOCOL_VERSION_KEY: PROTOCOL_VERSION } }
        });
        let (status, body) = post_raw(&app, &token, payload, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["result"]["resultType"].is_null(), "{body}");
        assert!(body["result"]["ttlMs"].is_null(), "{body}");

        // без _meta — прежнее поведение: initialize/ ping живы, tools без resultType
        let (status, body) = post_raw(
            &app,
            &token,
            json!({ "jsonrpc": "2.0", "id": 5, "method": "initialize", "params": {} }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["protocolVersion"], PROTOCOL_VERSION);
        let (status, body) = post_raw(
            &app,
            &token,
            json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"], json!({}));
    }

    #[tokio::test]
    async fn dual_era_version_gate_and_header_gate() {
        let (app, token, _dir) = app().await;

        // незнакомая версия на обычном методе и на discover — 400/-32022 с data
        for method in ["tools/list", "server/discover"] {
            let payload = json!({
                "jsonrpc": "2.0", "id": 1, "method": method,
                "params": { "_meta": { META_PROTOCOL_VERSION_KEY: "1900-01-01" } }
            });
            let (status, body) = post_raw(&app, &token, payload, &[]).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method}: {body}");
            assert_eq!(body["error"]["code"], -32022, "{body}");
            assert_eq!(body["error"]["data"]["requested"], "1900-01-01");
            assert_eq!(
                body["error"]["data"]["supported"],
                json!([MODERN_PROTOCOL_VERSION, PROTOCOL_VERSION])
            );
        }

        // modern без заголовка и с несовпадающим — 400/-32020
        for headers in [
            vec![],
            vec![("MCP-Protocol-Version", PROTOCOL_VERSION)],
            vec![("MCP-Protocol-Version", "1900-01-01")],
        ] {
            let mut payload = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
            payload["params"] = modern_meta();
            let (status, body) = post_raw(&app, &token, payload, &headers).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{headers:?}: {body}");
            assert_eq!(body["error"]["code"], -32020, "{body}");
        }

        // заголовок без _meta игнорируется (легаси)
        let (status, body) = post_raw(
            &app,
            &token,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn dual_era_modern_legacy_methods_are_404_legacy_unknown_is_200() {
        let (app, token, _dir) = app().await;
        for method in ["initialize", "ping", "no/such"] {
            let mut payload = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
            payload["params"] = modern_meta();
            let (status, body) = post_raw(
                &app,
                &token,
                payload,
                &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}: {body}");
            assert_eq!(body["error"]["code"], -32601, "{body}");
        }
        // легаси неизвестный метод — прежний HTTP 200
        let (status, body) = post_raw(
            &app,
            &token,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "no/such" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["error"]["code"], -32601, "{body}");
    }

    /// Modern tools/call с ошибкой тула (#2321): конверт isError
    /// сохраняет resultType=complete — ошибка операции, не транспорта.
    #[tokio::test]
    async fn dual_era_modern_tools_call_error_carries_result_type() {
        let (app, token, _dir) = app().await;
        let mut payload = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "no_such_tool", "arguments": {} }
        });
        payload["params"]["_meta"] = modern_meta()["_meta"].clone();
        let (status, body) = post_raw(
            &app,
            &token,
            payload,
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resultType"], "complete", "{body}");
        assert_eq!(body["result"]["isError"], json!(true), "{body}");
        assert!(body["result"]["ttlMs"].is_null(), "{body}");
    }

    /// Короткий ключ `_meta.protocolVersion` объявляет эру так же, как
    /// полный io.modelcontextprotocol/protocolVersion (#2321).
    #[tokio::test]
    async fn dual_era_short_meta_key_declares_modern() {
        let (app, token, _dir) = app().await;
        let payload = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/list",
            "params": { "_meta": { "protocolVersion": MODERN_PROTOCOL_VERSION } }
        });
        let (status, body) = post_raw(
            &app,
            &token,
            payload,
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resultType"], "complete", "{body}");
    }

    /// Modern-объявленный discover проходит тот же гейт заголовка,
    /// что остальные modern-методы (#2321): с заголовком — форма
    /// целиком, без него — 400/-32020 до диспетча.
    #[tokio::test]
    async fn dual_era_modern_discover_gated_by_header() {
        let (app, token, _dir) = app().await;
        let mut payload = json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover" });
        payload["params"] = modern_meta();
        let (status, body) = post_raw(
            &app,
            &token,
            payload.clone(),
            &[("MCP-Protocol-Version", MODERN_PROTOCOL_VERSION)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resultType"], "complete", "{body}");
        assert_eq!(
            body["result"]["supportedVersions"],
            json!([MODERN_PROTOCOL_VERSION, PROTOCOL_VERSION]),
            "{body}"
        );
        let (status, body) = post_raw(&app, &token, payload, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], -32020, "{body}");
    }

    /// Явная легаси-версия в _meta: заголовок не трогает запрос,
    /// даже несовпадающий (#2321).
    #[tokio::test]
    async fn dual_era_explicit_legacy_ignores_bogus_header() {
        let (app, token, _dir) = app().await;
        let payload = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/list",
            "params": { "_meta": { META_PROTOCOL_VERSION_KEY: PROTOCOL_VERSION } }
        });
        let (status, body) = post_raw(
            &app,
            &token,
            payload,
            &[("MCP-Protocol-Version", "1900-01-01")],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["result"]["resultType"].is_null(), "{body}");
    }

    /// #2605 UC-2: поименованный OAuth-клиент фиксируется автором
    /// комментария (kind oauth + снимок имени в карточке), а роль
    /// сессии сильнее клиента транспорта.
    #[tokio::test]
    async fn oauth_client_is_comment_author_over_the_wire() {
        let (oauth_router, gate, _clock, _dir) = crate::api::oauth::support::stand().await;
        let issued = crate::api::oauth::support::full_token(
            &oauth_router,
            "http://127.0.0.1:8099/cb",
            Some("mcp:tools"),
        )
        .await;
        gate.auth_server()
            .store()
            .patch_client(&issued.client_id, None, Some("Grok".to_string()), None)
            .await
            .expect("PATCH имени клиента")
            .expect("клиент существует");
        let (tools, _memory) = tool_hub(
            Arc::new(StubWiki),
            blob_usecase(),
            Arc::new(StubCronState::default()),
        );
        let app = router(Arc::new(McpState {
            tools: tools.clone(),
            oauth: Some(gate),
        }));
        let token = issued.access;

        async fn call(app: &Router, token: &str, name: &str, args: Value) -> String {
            let (_, body) = crate::api::test_support::call_tool_wire(app, name, args, token).await;
            let text = body["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(body["result"]["isError"] == json!(false), "{name}: {body}");
            text
        }

        let created = call(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: oauth author", "body": "## Постановка\n\nx.\n" }),
        )
        .await;
        let number = receipt_number(&created);
        call(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "привет от внешнего агента" }),
        )
        .await;
        let card = call(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "user" }),
        )
        .await;
        assert!(
            card.contains("actor: oauth/Grok"),
            "OAuth-автор со снимком имени: {card}"
        );

        // Иерархия: сессия слота сильнее клиента того же транспорта.
        let session = "ses_oauth_hierarchy2605";
        call(
            &app,
            &token,
            "task_claim",
            json!({ "number": number, "session": session }),
        )
        .await;
        call(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "по сессии слота", "session": session }),
        )
        .await;
        let card = call(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "dev" }),
        )
        .await;
        assert!(
            card.contains("actor: developer"),
            "роль сессии побеждает OAuth-клиента: {card}"
        );
        assert!(
            !card.contains("oauth/Grok"),
            "общий клиент не схлопывает роль сессии: {card}"
        );
    }

    /// #2682 S1(a): стенд с поименованным клиентом и фабричным списком
    /// гейта — прямой пост без валидного `session` отклоняется до
    /// гарда канала и до записи, с рецептом в тексте отказа.
    async fn factory_named_app(
        client_name: &str,
        factory_refs: &[&str],
    ) -> (Router, String, crate::api::oauth::support::TmpDir) {
        let (oauth_router, gate, _clock, dir) =
            crate::api::oauth::support::stand_with_factory_refs(factory_refs).await;
        let issued = crate::api::oauth::support::full_token(
            &oauth_router,
            "http://127.0.0.1:8099/cb",
            Some("mcp:tools"),
        )
        .await;
        gate.auth_server()
            .store()
            .patch_client(
                &issued.client_id,
                None,
                Some(client_name.to_string()),
                None,
            )
            .await
            .expect("PATCH имени клиента")
            .expect("клиент существует");
        let (tools, _memory) = tool_hub(
            Arc::new(StubWiki),
            blob_usecase(),
            Arc::new(StubCronState::default()),
        );
        let app = router(Arc::new(McpState {
            tools,
            oauth: Some(gate),
        }));
        (app, issued.access, dir)
    }

    async fn wire_text(app: &Router, token: &str, name: &str, args: Value) -> (bool, String) {
        let (_, body) = crate::api::test_support::call_tool_wire(app, name, args, token).await;
        let text = body["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        (body["result"]["isError"] == json!(true), text)
    }

    async fn wire_ok(app: &Router, token: &str, name: &str, args: Value) -> String {
        let (is_error, text) = wire_text(app, token, name, args).await;
        assert!(!is_error, "{name} обязан пройти: {text}");
        text
    }

    #[tokio::test]
    async fn factory_client_post_without_valid_session_is_refused_2682() {
        let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
        let created = wire_ok(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: factory session", "body": "## Постановка\n\nx.\n" }),
        )
        .await;
        let number = receipt_number(&created);

        // (a) без session — отказ с рецептом; пост в ленту не попал.
        let (is_error, text) = wire_text(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "пост без сессии" }),
        )
        .await;
        assert!(is_error, "фабричный пост без session отклонён: {text}");
        assert!(
            text.contains("`session` is required"),
            "рецепт обязательности в отказе: {text}"
        );
        assert!(
            text.contains("OPENCODE_SESSION_ID"),
            "источник значения в рецепте: {text}"
        );
        // До гарда канала: system-канал отклоняется раньше session-проверки
        // не должен — отказ обязан назвать session, а не канал.
        let (is_error, text) = wire_text(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "пост в system без сессии", "channel": "system" }),
        )
        .await;
        assert!(is_error, "отклонён: {text}");
        assert!(
            text.contains("`session` is required") && !text.contains("not writable"),
            "проверка session стоит до гарда канала: {text}"
        );
        // Low-1: неразвёрнутый литерал и пробелы — тот же отказ (форма входа).
        for bogus in ["$OPENCODE_SESSION_ID", "   "] {
            let (is_error, text) = wire_text(
                &app,
                &token,
                "task_comment",
                json!({ "number": number, "text": "мусорная сессия", "session": bogus }),
            )
            .await;
            assert!(is_error, "мусорная session отклонена: {text}");
            assert!(
                text.contains("`session` is required"),
                "тот же рецепт при мусорной форме: {text}"
            );
        }
        let card = wire_ok(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "user" }),
        )
        .await;
        assert!(
            !card.contains("пост без сессии") && !card.contains("мусорная сессия"),
            "отклонённые посты в ленте отсутствуют: {card}"
        );
    }

    #[tokio::test]
    async fn factory_client_post_with_unresolvable_session_passes_2682() {
        let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
        let created = wire_ok(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: manual session", "body": "## Постановка\n\nx.\n" }),
        )
        .await;
        let number = receipt_number(&created);
        // (b) слово владельца 8537: разрешимость не проверяется —
        // переданная формально валидная session проходит с OAuth-штампом.
        wire_ok(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "ручная сессия постит", "session": "ses_manual2682x" }),
        )
        .await;
        let card = wire_ok(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "user" }),
        )
        .await;
        assert!(
            card.contains("actor: oauth/opencode"),
            "неразрешившаяся session принята с OAuth-штампом: {card}"
        );
    }

    #[tokio::test]
    async fn non_factory_client_post_without_session_passes_2682() {
        let (app, token, _dir) = factory_named_app("Grok", &["opencode"]).await;
        let created = wire_ok(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: external client", "body": "## Постановка\n\nx.\n" }),
        )
        .await;
        let number = receipt_number(&created);
        // (c) клиент вне фабричного списка — прежний путь без обязательности.
        wire_ok(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "внешний постит без сессии" }),
        )
        .await;
        let card = wire_ok(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "user" }),
        )
        .await;
        assert!(
            card.contains("actor: oauth/Grok"),
            "внешний клиент как прежде: {card}"
        );
    }

    #[tokio::test]
    async fn factory_client_post_with_holder_session_stamps_role_2682() {
        let (app, token, _dir) = factory_named_app("opencode", &["opencode"]).await;
        let created = wire_ok(
            &app,
            &token,
            "task_create",
            json!({ "title": "t: holder session", "body": "## Постановка\n\nx.\n" }),
        )
        .await;
        let number = receipt_number(&created);
        let session = "ses_holder2682";
        wire_ok(
            &app,
            &token,
            "task_claim",
            json!({ "number": number, "session": session }),
        )
        .await;
        // (d) сессия-держатель фабричного клиента штампуется ролью слота.
        wire_ok(
            &app,
            &token,
            "task_comment",
            json!({ "number": number, "text": "пост держателя ячейки", "session": session }),
        )
        .await;
        let card = wire_ok(
            &app,
            &token,
            "task_get",
            json!({ "number": number, "comments_channel": "dev" }),
        )
        .await;
        assert!(
            card.contains("actor: developer"),
            "роль слота — автор поста: {card}"
        );
        assert!(
            !card.contains("oauth/opencode"),
            "фабричный клиент не схлопывает роль сессии: {card}"
        );
    }

    /// #2318: статичный bearer мёртв — произвольный токен (не OAuth
    /// access) гейт /mcp не открывает; живой OAuth-токен той же фикстуры
    /// discover проходит (dual_era_discover_and_modern_tools).
    #[tokio::test]
    async fn static_bearer_token_is_401_2318() {
        let (app, _token, _dir) = app().await;
        let (status, body) = post_raw(
            &app,
            "stand-static-token",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {} }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    }

    #[tokio::test]
    async fn discover_without_token_is_401() {
        let (app, _token, _dir) = app().await;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(axum::http::Method::POST)
                    .uri("/mcp")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover" })
                            .to_string(),
                    ))
                    .expect("request ok"),
            )
            .await
            .expect("service ok");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

use super::parse::{assistant_model, assistant_turn_error, turn_probe_of};
use super::*;
use std::sync::{Arc, Mutex};
use uwuwu_domain::{Agent, AgentSlot, ModelRef, SpawnModel};
use uwuwu_usecase::TurnError;

/// Ответ стаба на соединение (#2562): статус «DROP» — транспортный
/// обрыв без HTTP-ответа; иначе обычный canned-ответ.
fn stub_respond(stream: &mut impl std::io::Write, status: &str, body: &str) {
    if status == "DROP" {
        return;
    }
    let resp = format!(
        "{status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

/// Чтение одного запроса стаба: тело дочитывается по content-length.
fn stub_read_request(stream: &mut impl std::io::Read) -> String {
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let cl: usize = data[..pos]
                .split(|b| *b == b'\n')
                .find_map(|line| {
                    String::from_utf8_lossy(line)
                        .to_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse().ok())
                })
                .unwrap_or(0);
            if data.len() >= pos + 4 + cl {
                break;
            }
        }
    }
    let request_line =
        String::from_utf8_lossy(data.split(|b| *b == b'\n').next().unwrap_or(&[])).to_string();
    // версия HTTP отрезается: ассерты матчают METHOD path (строгий
    // pathname — класс двойного /api-префикса)
    request_line
        .trim_end()
        .strip_suffix(" HTTP/1.1")
        .unwrap_or_else(|| request_line.trim_end())
        .to_string()
}

/// Мульти-запросный стаб (#1221): canned-ответы по одному на
/// соединение, каждый (METHOD path) записывается — строгий pathname-
/// матч стережёт класс двойного /api-префикса (ADR-082, a67a8505).
fn stub_multi(responses: Vec<(&'static str, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let queue = Arc::new(Mutex::new(responses));
    let hits2 = hits.clone();
    std::thread::spawn(move || loop {
        let (status, body) = {
            let mut q = queue.lock().expect("queue lock");
            if q.is_empty() {
                return;
            }
            q.remove(0)
        };
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        hits2
            .lock()
            .expect("hits lock")
            .push(stub_read_request(&mut stream));
        stub_respond(&mut stream, status, &body);
    });
    (format!("http://127.0.0.1:{port}"), hits)
}

fn spec(agent: AgentSlot, model: ModelRef, variant: Option<&str>) -> SessionSpec {
    SessionSpec {
        directory: "/tmp".into(),
        title: "t".into(),
        agent,
        custom_agent: None,
        model,
        variant: variant.map(str::to_string),
        bootstrap: false,
    }
}

#[test]
fn body_always_carries_model_from_server_map() {
    // #1154 (решение владельца 17.11): модель — карта сервера, тело
    // спавна несёт её всегда (деф-файлы моделей не несут)
    let with = create_session_body(&spec(
        AgentSlot::Role(Agent::Dreamer),
        ModelRef::new("opencode-go", "hy4-flash-free"),
        Some("high"),
    ));
    assert_eq!(with["agent"], "dreamer");
    assert_eq!(with["model"]["providerID"], "opencode-go");
    assert_eq!(with["model"]["id"], "hy4-flash-free");
    assert_eq!(with["model"]["variant"], "high");

    let without = create_session_body(&spec(
        AgentSlot::Default,
        ModelRef::new("zai-coding-plan", "glm-5.4"),
        None,
    ));
    assert!(without.get("agent").is_none(), "Default — без agent");
    assert_eq!(
        without["model"]["id"], "glm-5.4",
        "модель в теле всегда (карта сервера)"
    );
}

/// Тело смены модели несёт ровно ту модель, что и спавн (#1923):
/// карта сервера, вариант — из алиаса, без деф-агентских моделей.
#[test]
fn switch_model_body_carries_server_map_model() {
    let with = switch_model_body(&SpawnModel::parse("opencode-go/hy4-flash-free#high").unwrap());
    assert_eq!(with["model"]["providerID"], "opencode-go");
    assert_eq!(with["model"]["id"], "hy4-flash-free");
    assert_eq!(with["model"]["variant"], "high");

    let without = switch_model_body(&SpawnModel::parse("zai-coding-plan/glm-5.4").unwrap());
    assert!(
        without["model"].get("variant").is_none(),
        "без варианта — поле не шлём"
    );
}

/// Идемпотентность (#1923): совпадающая модель — только GET пробы,
/// POST смены не шлём (лишний model-switched сдвинул бы активность
/// и мог съесть свежесть коммента на wakeup).
#[tokio::test]
async fn switch_model_skips_post_when_session_already_current() {
    let (base, hits) = stub_multi(vec![(
        "HTTP/1.1 200 OK",
        r#"{"data":{"model":{"providerID":"p","id":"m","variant":"high"}}}"#.into(),
    )]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let changed = client
        .switch_model("ses_x", SpawnModel::parse("p/m#high").unwrap())
        .await
        .expect("switch_model");
    assert!(!changed, "совпадающая модель не менялась");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/session/ses_x"],
        "совпадающая модель — без POST /model"
    );
}

/// Живая форма 2.4.4 (ревью Common-1): модель карты без #variant
/// нормализуется исполнителем в "default" — сверка не должна слать
/// POST вечно и сдвигать активность ленты каждые poll_sec.
#[tokio::test]
async fn switch_model_skips_post_when_default_variant_matches() {
    let (base, hits) = stub_multi(vec![(
        "HTTP/1.1 200 OK",
        r#"{"data":{"model":{"providerID":"p","id":"m","variant":"default"}}}"#.into(),
    )]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let changed = client
        .switch_model("ses_x", SpawnModel::parse("p/m").unwrap())
        .await
        .expect("switch_model");
    assert!(!changed, "вариант без #variant = default — POST не нужен");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/session/ses_x"],
        "модель без варианта: только GET пробы"
    );
}

/// Расхождение — POST с моделью карты, результат честно сообщает,
/// что модель сменена (для лог-события с номером задачи).
#[tokio::test]
async fn switch_model_posts_and_reports_change_when_stale() {
    let (base, hits) = stub_multi(vec![
        (
            "HTTP/1.1 200 OK",
            r#"{"data":{"model":{"providerID":"p","id":"old","variant":"default"}}}"#.into(),
        ),
        ("HTTP/1.1 204 No Content", "".into()),
    ]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let changed = client
        .switch_model("ses_x", SpawnModel::parse("p/new").unwrap())
        .await
        .expect("switch_model");
    assert!(changed, "расхождение модели — POST и факт смены");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/session/ses_x", "POST /api/session/ses_x/model"]
    );
}

/// 404 между liveness-пробой и сменой модели (#1923/#1288):
/// классифицированный SessionNotFound, без тихой доставки промпта.
#[tokio::test]
async fn switch_model_classifies_404_between_liveness_and_switch() {
    let (base, hits) = stub_multi(vec![
        (
            "HTTP/1.1 200 OK",
            r#"{"data":{"model":{"providerID":"p","id":"old"}}}"#.into(),
        ),
        ("HTTP/1.1 404 Not Found", "{}".into()),
    ]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let err = client
        .switch_model("ses_x", SpawnModel::parse("p/new#high").unwrap())
        .await
        .expect_err("404 — отказ, не тишина");
    assert!(
        matches!(err, UsecaseError::SessionNotFound(_)),
        "expected SessionNotFound, got {err:?}"
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/session/ses_x", "POST /api/session/ses_x/model"],
        "источник текущей модели — GET, смена — POST"
    );
}

#[test]
fn message_array_takes_both_response_shapes() {
    // 17.11: opencode 2.3 отдаёт {data:[...]} — last_activity_ms знал
    // только голый массив, вечное Ok(None) гасил сталл-детект
    let bare = serde_json::json!([{ "type": "assistant" }]);
    let wrapped = serde_json::json!({ "data": [{ "type": "assistant" }] });
    assert_eq!(message_array(&bare).map(Vec::len), Some(1));
    assert_eq!(message_array(&wrapped).map(Vec::len), Some(1));
    assert!(message_array(&serde_json::json!({})).is_none());
}

/// #2496 срез 1: экспортный GET классифицируется check_session —
/// 404/400 ответа исполнителя = typed SessionNotFound (роутер отличает
/// «сессии нет нигде» от транспортного отказа), прочие статусы —
/// прежний Session.
#[tokio::test]
async fn export_classifies_404_and_400_as_session_not_found() {
    for status in ["HTTP/1.1 404 Not Found", "HTTP/1.1 400 Bad Request"] {
        let base = stub_server(status, "application/json", "{}");
        let client = OpencodeClient::new(base, "pw".into(), None);
        let err = client
            .export_session("ses_gone12345678")
            .await
            .expect_err("экспорт отсутствующей сессии — отказ");
        assert!(
            matches!(err, UsecaseError::SessionNotFound(_)),
            "{status}: expected SessionNotFound, got {err:?}"
        );
    }
    let base = stub_server("HTTP/1.1 502 Bad Gateway", "application/json", "{}");
    let client = OpencodeClient::new(base, "pw".into(), None);
    let err = client
        .export_session("ses_gone12345678")
        .await
        .expect_err("502 экспорта — отказ");
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "expected Session, got {err:?}"
    );
}

/// Страница листинга сборки (#2562): `count` плоских элементов
/// msg_{start}.. и cursor.next (Some — строкой, None — без курсора).
fn export_page(start: usize, count: usize, next: Option<&str>) -> String {
    let items: Vec<Value> = (start..start + count)
        .map(|i| {
            let ty = match i % 4 {
                0 => "system",
                1 => "shell",
                2 => "idle",
                _ => "assistant",
            };
            serde_json::json!({ "id": format!("msg_{i}"), "type": ty, "time": { "created": i } })
        })
        .collect();
    match next {
        Some(next) => serde_json::json!({ "data": items, "cursor": { "next": next } }).to_string(),
        None => serde_json::json!({ "data": items }).to_string(),
    }
}

const EXPORT_OK: &str = "HTTP/1.1 200 OK";
const INFO_SES_X: &str = r#"{"data":{"id":"ses_x","title":"probe"}}"#;

/// #2562 пин (з): целый экспорт умирает транспортом — сборка из
/// GET /session и двух страниц листинга (полная + короткая) даёт
/// {info, messages} дословно: служебный system/shell/idle проходят.
#[tokio::test]
async fn export_fallback_assembles_verbatim_from_pages_after_transport() {
    let (base, hits) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, export_page(0, 50, Some("a+b/c=%"))),
        (EXPORT_OK, export_page(50, 2, Some("cur3"))),
    ]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let text = client
        .export_session("ses_x")
        .await
        .expect("fallback собирает дамп");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(
        value["info"],
        serde_json::json!({ "id": "ses_x", "title": "probe" })
    );
    let messages = value["messages"].as_array().expect("messages — массив");
    assert_eq!(messages.len(), 52);
    assert_eq!(messages[0]["type"], "system");
    assert_eq!(messages[1]["type"], "shell");
    assert_eq!(messages[51]["id"], "msg_51");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            "GET /api/experimental/session/ses_x/export",
            "GET /api/session/ses_x",
            "GET /api/session/ses_x/message?limit=50&order=asc",
            "GET /api/session/ses_x/message?limit=50&cursor=a%2Bb%2Fc%3D%25",
        ],
        "целый экспорт, info, листинг asc, продолжение по курсору без order; \
         живой курсор — base64 со знаками +/= — percent-encode запинен (Low ревью #2562)"
    );
}

/// #2562 пин (и): Null-тело целого экспорта при живом листинге —
/// гард Null ведёт в ту же сборку, а не в строку «null».
#[tokio::test]
async fn export_fallback_assembles_after_null_body() {
    let (base, _hits) = stub_multi(vec![
        (EXPORT_OK, "null".into()),
        (EXPORT_OK, INFO_SES_X.into()),
        (
            EXPORT_OK,
            r#"{"data":[{"id":"msg_1","type":"user","text":"hi"}]}"#.into(),
        ),
    ]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let text = client
        .export_session("ses_x")
        .await
        .expect("Null целого — сборка");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(value["messages"][0]["text"], "hi");
}

/// #2562 пин (й): 404 целого экспорта — SessionNotFound прежним
/// контрактом (#2496), листинг не дёргается ни разу.
#[tokio::test]
async fn export_404_never_touches_listing() {
    let (base, hits) = stub_multi(vec![("HTTP/1.1 404 Not Found", "{}".into())]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let err = client
        .export_session("ses_x")
        .await
        .expect_err("404 целого — отказ");
    assert!(
        matches!(err, UsecaseError::SessionNotFound(_)),
        "expected SessionNotFound, got {err:?}"
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/experimental/session/ses_x/export"],
        "сборка при 404 не запускается"
    );
}

/// #2562 пин (к): дубль id и внутри страницы, и между страницами —
/// громкий Session без частичного дампа.
#[tokio::test]
async fn export_fallback_rejects_duplicate_ids_anywhere() {
    // Внутри одной страницы.
    let page = r#"{"data":[{"id":"msg_1","type":"user"},{"id":"msg_1","type":"user"}]}"#;
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, page.into()),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("дубль внутри страницы — громкий отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    // Между страницами.
    let dup = r#"{"data":[{"id":"msg_0","type":"user"}]}"#;
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, export_page(0, 50, Some("cur2"))),
        (EXPORT_OK, dup.into()),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("дубль между страницами — громкий отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
}

/// #2562 пин (к): повтор cursor.next между страницами — громкий
/// Session, зацикленная сборка не уходит вызывающему.
#[tokio::test]
async fn export_fallback_rejects_repeated_cursor() {
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, export_page(0, 50, Some("curX"))),
        (EXPORT_OK, export_page(50, 50, Some("curX"))),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("повтор курсора — громкий отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
}

/// #2562 пин (л): транспорт второй страницы пробрасывается как
/// ExecutorTransport — в общий бюджет ретрая веера (#2562).
#[tokio::test]
async fn export_fallback_page_transport_stays_transport() {
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, export_page(0, 50, Some("cur2"))),
        ("DROP", String::new()),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("транспорт страницы — отказ");
    assert!(
        matches!(err, UsecaseError::ExecutorTransport(_)),
        "expected ExecutorTransport, got {err:?}"
    );
}

/// #2562 пин (м): короткая первая страница завершает сборку, даже
/// когда носитель несёт на ней cursor.next (живая форма от проба среза 0):
/// терминация — по длине страницы, курсор не используется.
#[tokio::test]
async fn export_fallback_short_page_terminates_despite_cursor() {
    let page = r#"{"data":[{"id":"msg_1","type":"user"}],"cursor":{"next":"curIgnored"}}"#;
    let (base, hits) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, page.into()),
    ]);
    let client = OpencodeClient::new(base, "pw".into(), None);
    let text = client
        .export_session("ses_x")
        .await
        .expect("короткая страница — конец списка");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(value["messages"].as_array().unwrap().len(), 1);
    assert_eq!(hits.lock().unwrap().len(), 3, "второй страницы нет");
}

/// #2562 пин (н): полная страница без cursor.next — громкий Session:
/// трактовка «конец списка» молча режет хвост на границе, кратной limit.
#[tokio::test]
async fn export_fallback_full_page_without_cursor_is_loud_session() {
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, export_page(0, 50, None)),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("полная страница без курсора — громкий отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
}

/// #2562 пин (о): битые формы сборки — громкие классы по контракту:
/// конверт страницы и info (не-объект/чужой id) — Session; Null
/// страницы/info — ExecutorTransport; элемент без id и не-объект
/// элемент — Session.
#[tokio::test]
async fn export_fallback_rejects_broken_shapes_by_class() {
    async fn run(responses: Vec<(&'static str, String)>) -> uwuwu_usecase::UsecaseResult<String> {
        let (base, _h) = stub_multi(responses);
        OpencodeClient::new(base, "pw".into(), None)
            .export_session("ses_x")
            .await
    }
    let drop = || ("DROP", String::new());
    let info = || (EXPORT_OK, INFO_SES_X.to_string());
    // Битый конверт страницы.
    let err = run(vec![drop(), info(), (EXPORT_OK, r#"{"nope":[]}"#.into())])
        .await
        .expect_err("битый конверт — отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    // Info не-объект.
    let err = run(vec![drop(), (EXPORT_OK, r#"{"data":[1]}"#.into())])
        .await
        .expect_err("info не-объект — отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    // Info с чужим id.
    let err = run(vec![
        drop(),
        (EXPORT_OK, r#"{"data":{"id":"ses_other"}}"#.into()),
    ])
    .await
    .expect_err("чужой id info — отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    // Null info — транспортный класс (гард Null).
    let err = run(vec![drop(), (EXPORT_OK, "null".into())])
        .await
        .expect_err("Null info — отказ");
    assert!(matches!(err, UsecaseError::ExecutorTransport(_)), "{err:?}");
    // Null страницы — транспортный класс; держится после одного повтора
    // (#3019), текст прямо говорит: сессия жива, это не session_gone.
    let err = run(vec![
        drop(),
        info(),
        (EXPORT_OK, "null".into()),
        (EXPORT_OK, "null".into()),
    ])
    .await
    .expect_err("Null страницы — отказ");
    assert!(matches!(err, UsecaseError::ExecutorTransport(_)), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("NOT session_gone"), "{text}");
    assert!(text.contains("page 1"), "{text}");
    // Null страницы, повтор удался — сборка завершена, отказа нет.
    let ok = run(vec![
        drop(),
        info(),
        (EXPORT_OK, "null".into()),
        (EXPORT_OK, export_page(0, 2, None)),
    ])
    .await
    .expect("Null страницы после повтора — сборка");
    assert_eq!(
        serde_json::from_str::<Value>(&ok).unwrap()["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // Элемент без id.
    let err = run(vec![
        drop(),
        info(),
        (EXPORT_OK, r#"{"data":[{"type":"user"}]}"#.into()),
    ])
    .await
    .expect_err("элемент без id — отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    // Не-объект элемент.
    let err = run(vec![
        drop(),
        info(),
        (EXPORT_OK, r#"{"data":["x"]}"#.into()),
    ])
    .await
    .expect_err("не-объект элемент — отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
}

/// #2562 Low ревью: классификация страницы листинга по живой пробе
/// флота 2.5.1 — отсутствующая сессия отвечает 404
/// (SessionNotFoundError, typed), параметрический отказ (потолок
/// limit, order с курсором) — HTTP 400 (InvalidRequestError/
/// InvalidCursorError): 400 страницы обязан быть громким Session,
/// иначе веер «400 держателя + 404 остальных» соберёт ложный typed
/// session_gone для живой сессии.
#[tokio::test]
async fn export_fallback_page_classifies_404_typed_400_loud() {
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (
            "HTTP/1.1 404 Not Found",
            r#"{"_tag":"SessionNotFoundError"}"#.into(),
        ),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("404 страницы — typed отказ");
    assert!(
        matches!(err, UsecaseError::SessionNotFound(_)),
        "expected SessionNotFound, got {err:?}"
    );
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (
            "HTTP/1.1 400 Bad Request",
            r#"{"_tag":"InvalidRequestError","message":"Expected a value less than or equal to 200"}"#.into(),
        ),
    ]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("400 страницы — громкий отказ");
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "400 параметрического класса — громкий Session, не typed; got {err:?}"
    );
}

/// #2562 Low ревью: голый массив как конверт страницы и пустая первая
/// страница — честный успешный конец сборки.
#[tokio::test]
async fn export_fallback_bare_array_and_empty_pages_finish() {
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (
            EXPORT_OK,
            r#"[{"id":"msg_1","type":"user"},{"id":"msg_2","type":"idle"}]"#.into(),
        ),
    ]);
    let text = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect("голый массив страницы — сборка");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(value["messages"].as_array().unwrap().len(), 2);
    let (base, _h) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (EXPORT_OK, r#"{"data":[]}"#.into()),
    ]);
    let text = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect("пустая первая страница — пустая лента, не отказ");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(value["messages"].as_array().unwrap().len(), 0);
}

/// #2562 Low ревью: кап страниц сборки — громкий Session после
/// EXPORT_MAX_PAGES полных страниц, бесконечной сборке нет пути.
#[tokio::test]
async fn export_fallback_page_cap_is_loud_session() {
    let mut responses: Vec<(&'static str, String)> =
        vec![("DROP", String::new()), (EXPORT_OK, INFO_SES_X.into())];
    for i in 0..1000usize {
        let next = format!("n{i}");
        responses.push((EXPORT_OK, export_page(i * 50, 50, Some(&next))));
    }
    let (base, _h) = stub_multi(responses);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("кап страниц — громкий отказ");
    assert!(matches!(err, UsecaseError::Session(_)), "{err:?}");
    assert!(err.to_string().contains("кап"), "{err}");
}

/// #2562 (тестер): Session-класс целого экспорта (HTTP 500) сборку
/// НЕ запускает — fallback триггерится только ExecutorTransport и
/// Null-телом (контракт сборки); листинг не дёргается ни разу.
#[tokio::test]
async fn export_session_class_500_never_touches_listing() {
    let (base, hits) = stub_multi(vec![("HTTP/1.1 500 Internal Server Error", "{}".into())]);
    let err = OpencodeClient::new(base, "pw".into(), None)
        .export_session("ses_x")
        .await
        .expect_err("500 целого — громкий отказ");
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "expected Session, got {err:?}"
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/experimental/session/ses_x/export"],
        "сборка при Session-классе целого экспорта не запускается"
    );
}

/// #2562 (тестер): композиция веер×адаптер сквозняком — транспортный
/// обрыв страницы сборки на первой попытке держателя пробрасывается
/// в бюджет веера, повтор к тому же держателю пересобирает экспорт
/// с целого и успешен; второй исполнитель при этом не нужен.
/// Отдельные слои запинены (л) в адаптере и (а)/(е) в роутере, но
/// состав «страница упала → веер повторил операцию целиком» — нет.
#[tokio::test]
async fn export_fan_retries_assemble_after_page_transport() {
    let (base, hits) = stub_multi(vec![
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        ("DROP", String::new()),
        ("DROP", String::new()),
        (EXPORT_OK, INFO_SES_X.into()),
        (
            EXPORT_OK,
            r#"{"data":[{"id":"msg_1","type":"user","text":"hi"}]}"#.into(),
        ),
    ]);
    let holder = OpencodeClient::new(base, "pw".into(), None);
    let (miss_base, miss_hits) = stub_multi(vec![("HTTP/1.1 404 Not Found", "{}".into())]);
    let miss = OpencodeClient::new(miss_base, "pw".into(), None);
    let router = uwuwu_usecase::SessionRouter::new(
        "node-a",
        Arc::new(holder),
        vec![("node-b".to_string(), Arc::new(miss))],
        std::collections::HashMap::new(),
    );
    let text = router
        .export_session_any("ses_x")
        .await
        .expect("повтор веера пересобирает экспорт после обрыва страницы");
    let value: Value = serde_json::from_str(&text).expect("дамп — JSON");
    assert_eq!(value["info"]["id"], "ses_x");
    assert_eq!(value["messages"][0]["text"], "hi");
    let holder_hits = hits.lock().unwrap();
    assert_eq!(
        holder_hits
            .iter()
            .filter(|h| h.contains("/experimental/session/ses_x/export"))
            .count(),
        2,
        "веер повторил операцию целиком с запроса целого экспорта: {holder_hits:?}"
    );
    assert!(
        miss_hits.lock().unwrap().is_empty(),
        "второй исполнитель не дёргается при успехе держателя со второй попытки"
    );
}

#[test]
fn unwrap_export_strips_data_envelope_in_both_shapes() {
    // #2270: единственная форма экспорта — {info, messages} без data.
    let object = serde_json::json!({
        "data": { "info": { "id": "ses_1" }, "messages": [] }
    });
    let out = unwrap_export(&object);
    let parsed: Value = serde_json::from_str(&out).expect("экспорт — JSON");
    assert_eq!(parsed["info"]["id"], "ses_1");
    assert!(parsed.get("data").is_none(), "обёртка снята: {out}");
    let text = serde_json::json!({ "data": "plain text" });
    assert_eq!(unwrap_export(&text), "plain text");
    let bare = serde_json::json!({ "info": {}, "messages": [] });
    assert_eq!(unwrap_export(&bare), bare.to_string());
}

#[test]
fn shell_output_reads_live_carrier_shape() {
    // Живая форма shell-сообщения opencode 2.3.2 (throwaway-проба
    // #1526: POST shell → 204, в ленте type shell с output.output,
    // user-сообщений и assistant-поворота нет, токены 0):
    // завершённое сообщение своей команды — текст вывода, чужое и
    // running — None
    let cmd = "$HOME/uwuwu-agent/server/ops/task-env-gc.sh sweep 1431 1432";
    let live = serde_json::json!({
        "id": "msg_x", "type": "shell",
        "time": { "created": 1795587829146u64, "completed": 1795587829630u64 },
        "shellID": "sh_x", "command": cmd,
        "status": "exited", "exit": 0,
        "output": { "output": "ENV-GC 1431 SWEPT\nENV-GC 1432 ABSENT\n", "cursor": 34, "size": 34, "truncated": false }
    });
    assert_eq!(
        shell_output(&live, cmd).as_deref(),
        Some("ENV-GC 1431 SWEPT\nENV-GC 1432 ABSENT\n"),
        "живая форма: output завершённого shell своей команды"
    );
    let running = serde_json::json!({
        "id": "msg_y", "type": "shell", "command": cmd,
        "status": "running", "output": { "output": "", "cursor": 0, "size": 0, "truncated": false }
    });
    assert!(
        shell_output(&running, cmd).is_none(),
        "running — исхода нет"
    );
    let foreign = serde_json::json!({
        "id": "msg_z", "type": "shell", "command": "other",
        "status": "exited", "exit": 0,
        "output": { "output": "x", "cursor": 1, "size": 1, "truncated": false }
    });
    assert!(
        shell_output(&foreign, cmd).is_none(),
        "чужая команда — не наш вывод"
    );
    // user-сообщения env-gc больше не существует: slash-команда
    // вырезана (#1526 — мусорные сессии «ENV-GC … / Служебная
    // команда…» в листинге исполнителя)
    let user = serde_json::json!({ "id": "msg_u", "type": "user", "text": "ENV-GC 1431 SWEPT" });
    assert!(
        shell_output(&user, cmd).is_none(),
        "user-сообщение — не shell-вывод"
    );
}

#[test]
fn zombie_turn_stops_holding_slot_when_updates_stop() {
    // #409/#1547: оборванный ход держит busy > idle навсегда, но
    // перестаёт обновляться. Свежая сессия держит слот; протухшая — нет.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let fresh = serde_json::json!({
        "id": "s1", "agent": "developer",
        "time": {
            "busy": now - 60_000, "idle": now - 120_000,
            "updated": now - 30_000
        }
    });
    let stale = serde_json::json!({
        "id": "s2", "agent": "developer",
        "time": {
            "busy": now - 31 * 60_000, "idle": now - 60 * 60_000,
            "updated": now - 31 * 60_000
        }
    });
    let idle_cleared = serde_json::json!({
        "id": "s3", "agent": "developer",
        "time": {
            "busy": now - 60 * 60_000, "idle": now - 5 * 60_000,
            "updated": now - 30_000
        }
    });
    assert!(session_busy(&fresh, now), "свежий ход — busy");
    assert!(!session_busy(&stale, now), "зомби-ход молчит — не busy");
    assert!(
        !session_busy(&idle_cleared, now),
        "idle новее busy — не busy"
    );
}

#[test]
fn long_running_turn_holds_slot_while_session_keeps_updating() {
    // #1547: живой ход длиннее 30 минут держит слот, пока лента обновляется.
    // Возраст time.busy сам по себе не означает оборванный ход.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let long_live = serde_json::json!({
        "id": "s1", "agent": "developer",
        "time": {
            "busy": now - 35 * 60_000,
            "idle": now - 36 * 60_000,
            "updated": now - 30_000
        }
    });
    assert!(session_busy(&long_live, now), "длинный живой ход — busy");
}

#[test]
fn fresh_busy_flag_without_updates_does_not_hold_slot() {
    // #1547: расхождение со старым правилом — флаг свежий, но лента
    // молчит дольше 30 минут. Такой ход слот не держит.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let silent = serde_json::json!({
        "id": "s1", "agent": "developer",
        "time": {
            "busy": now - 60_000, "idle": now - 120_000,
            "updated": now - 31 * 60_000
        }
    });
    assert!(
        !session_busy(&silent, now),
        "свежий флаг без обновлений — не busy"
    );
}

#[test]
fn session_without_updated_field_does_not_hold_slot() {
    // #1547: поле обязательно — до правки сессия считалась busy по флагу.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let no_updated = serde_json::json!({
        "id": "s1", "agent": "developer",
        "time": { "busy": now - 60_000, "idle": now - 120_000 }
    });
    assert!(
        !session_busy(&no_updated, now),
        "без time.updated слот не держится"
    );
}

#[tokio::test]
async fn assistant_reply_reads_tool_calls_finish_from_live_tail() {
    // #2150: живой хвост шага с тулой — assistant с finish=tool-calls
    // остаётся последним содержательным сообщением, пока идёт долгий
    // foreground-шаг. Именно этот маркер переживает тишину ленты.
    let tail = serde_json::json!({
        "data": [{
            "id": "msg_t", "type": "assistant", "finish": "tool-calls",
            "content": [{"type": "text", "text": ""}],
            "time": { "created": 1790000000000u64 }
        }]
    })
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", tail)]);
    let reply = client(&base)
        .last_assistant_reply("ses1")
        .await
        .expect("reply probe")
        .expect("assistant message");
    assert_eq!(reply.finish.as_deref(), Some("tool-calls"));
    assert!(
        reply.is_latest,
        "последний содержательный блок — ассистент с tool-calls"
    );
}

#[tokio::test]
async fn assistant_reply_reads_rate_limit_error_and_model_2786() {
    // #2786: живой хвост 2.5.1 после терминального 429 модели: idle с
    // outcome failed и error, assistant с finish=error, model и error;
    // тело провайдера лежит в response.body.
    let tail = serde_json::json!({
        "data": [
            {
                "id": "msg_i", "type": "idle", "outcome": "failed",
                "error": { "type": "provider.rate-limit",
                    "message": "rate_limit_error: Usage limit reached for 5 hour" },
                "time": { "created": 1796990060702u64 }
            },
            {
                "id": "msg_a", "type": "assistant", "finish": "error",
                "model": { "id": "glm-5.4", "providerID": "zai-coding-plan", "variant": "high" },
                "error": { "type": "provider.rate-limit",
                    "message": "rate_limit_error: Usage limit reached for 5 hour",
                    "response": { "body": "{\"error\":{\"code\":\"1308\"}}" } },
                "content": [{ "type": "reasoning", "text": "..." }],
                "time": { "created": 1796990059955u64, "completed": 1796990060697u64 }
            }
        ]
    })
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", tail)]);
    let reply = client(&base)
        .last_assistant_reply("ses1")
        .await
        .expect("reply probe")
        .expect("assistant message");
    assert_eq!(reply.finish.as_deref(), Some("error"));
    assert!(reply.is_latest && reply.finished);
    let model = reply.model.expect("model");
    assert_eq!(
        (model.provider(), model.id()),
        ("zai-coding-plan", "glm-5.4")
    );
    let err = reply.error.expect("error");
    assert_eq!(err.kind, "provider.rate-limit");
    assert!(err.is_rate_limited());

    // билинговый provider.quota 402 — не rate-limit
    let billing = serde_json::json!({
        "error": { "type": "provider.quota", "status": 402, "message": "Billing verification failed" }
    });
    assert!(!assistant_turn_error(&billing)
        .expect("err")
        .is_rate_limited());
    // 429 в теле провайдера без статуса в error — rate-limit
    let body_only = serde_json::json!({
        "error": { "type": "provider.api", "response": { "body": "{\"status\":429}" } }
    });
    assert!(assistant_turn_error(&body_only)
        .expect("err")
        .is_rate_limited());
    assert!(assistant_model(&billing).is_none());
    // #2875: usage (1308) vs concurrency (1302) по телу; usage старше.
    assert!(err.is_usage_limited() && !err.is_concurrency_limited());
    let concurrency = serde_json::json!({
        "error": { "type": "provider.rate-limit", "status": 429,
            "message": "Rate limit reached for requests",
            "response": { "body": "{\"error\":{\"code\":\"1302\",\"message\":\"Rate limit reached for requests\"}}" } }
    });
    let conc = assistant_turn_error(&concurrency).expect("err");
    assert!(conc.is_rate_limited() && conc.is_concurrency_limited());
    assert!(!conc.is_usage_limited());
}

// --- Проба терминального хода (#2793): формы среза 0, пины T1–T9 ---

type ProbeErr = (&'static str, Option<u16>, &'static str);

fn probe_err_json(err: &ProbeErr) -> serde_json::Value {
    let (kind, status, message) = err;
    let mut obj = serde_json::json!({ "type": kind, "message": message });
    if let Some(s) = status {
        obj["status"] = serde_json::json!(*s);
    }
    obj
}

fn probe_idle(outcome: &str, created: u64, err: Option<ProbeErr>) -> serde_json::Value {
    let mut m = serde_json::json!({
        "id": format!("msg_idle_{created}"), "type": "idle", "outcome": outcome,
        "time": { "created": created }
    });
    if let Some(e) = &err {
        m["error"] = probe_err_json(e);
    }
    m
}

fn probe_asst(created: u64, finish: Option<&str>, err: Option<ProbeErr>) -> serde_json::Value {
    let mut m = serde_json::json!({
        "id": format!("msg_asst_{created}"), "type": "assistant",
        "content": [{ "type": "text", "text": "" }],
        "time": { "created": created }
    });
    if let Some(f) = finish {
        m["finish"] = serde_json::json!(f);
    }
    if let Some(e) = &err {
        m["error"] = probe_err_json(e);
    }
    m
}

fn probe_user(created: u64) -> serde_json::Value {
    serde_json::json!({
        "id": format!("msg_user_{created}"), "type": "user",
        "content": [{ "type": "text", "text": "ping" }],
        "time": { "created": created }
    })
}

#[test]
fn turn_probe_t1_repeatedly_idle_failed_is_returnable() {
    // T1: idle{failed, aborted-repeatedly} над ассистентом без error
    // → returnable, смерть из idle (repeatedly-форма среза 0).
    let probe = turn_probe_of(&[
        probe_idle(
            "failed",
            2000,
            Some((
                "aborted",
                None,
                "Execution was interrupted repeatedly; will not be resumed",
            )),
        ),
        probe_asst(1000, None, None),
    ]);
    assert!(probe.returnable_turn(), "repeatedly-форма возвращается");
    assert_eq!(probe.death_created_ms, Some(2000));
    assert_eq!(probe.idle_outcome.as_deref(), Some("failed"));
    assert!(!probe.superseded);
}

#[test]
fn turn_probe_t2_interrupt_assistant_error_is_returnable() {
    // T2: idle{interrupted} + ассистент{finish error, aborted Step}
    // → returnable, смерть из ассистента (interrupt-форма среза 0).
    let probe = turn_probe_of(&[
        probe_idle("interrupted", 2000, None),
        probe_asst(
            1000,
            Some("error"),
            Some(("aborted", None, "Step interrupted")),
        ),
    ]);
    assert!(probe.returnable_turn());
    assert_eq!(probe.death_created_ms, Some(1000));
    assert_eq!(probe.idle_outcome.as_deref(), Some("interrupted"));
}

#[test]
fn turn_probe_t3_provider_auth_is_not_returnable() {
    // T3: idle{failed, provider.auth} + ассистент{error auth}
    // → не returnable (парковка владельцу), error виден для подписи.
    let probe = turn_probe_of(&[
        probe_idle(
            "failed",
            2000,
            Some(("provider.auth", Some(401), "Unauthorized")),
        ),
        probe_asst(
            1000,
            Some("error"),
            Some(("provider.auth", Some(401), "Unauthorized")),
        ),
    ]);
    assert!(!probe.returnable_turn());
    assert_eq!(probe.error.expect("error").kind, "provider.auth");
    assert_eq!(probe.death_created_ms, Some(2000));
}

#[test]
fn turn_probe_t4_stop_assistant_has_no_error() {
    // T4: stop-ассистент → ошибки нет.
    let probe = turn_probe_of(&[probe_asst(1000, Some("stop"), None)]);
    assert!(probe.error.is_none());
    assert!(!probe.returnable_turn());
}

#[test]
fn turn_probe_t5_newest_user_does_not_supersede() {
    // T5: user новейший после aborted (висящий пинг) → НЕ superseded,
    // returnable, error виден.
    let probe = turn_probe_of(&[
        probe_user(3000),
        probe_idle("failed", 2000, Some(("aborted", None, "Step interrupted"))),
        probe_asst(
            1000,
            Some("error"),
            Some(("aborted", None, "Step interrupted")),
        ),
    ]);
    assert!(!probe.superseded, "user-промпт не отменяет возврат");
    assert!(probe.returnable_turn());
    assert_eq!(probe.error.expect("error").kind, "aborted");
}

#[test]
fn turn_probe_t6_newer_finished_assistant_supersedes() {
    // T6: новейший ассистент stop после aborted → superseded,
    // error виден для подписи парковки.
    let probe = turn_probe_of(&[
        probe_asst(3000, Some("stop"), None),
        probe_idle("failed", 2000, Some(("aborted", None, "Step interrupted"))),
        probe_asst(
            1000,
            Some("error"),
            Some(("aborted", None, "Step interrupted")),
        ),
    ]);
    assert!(probe.superseded);
    assert!(!probe.returnable_turn());
    assert_eq!(probe.error.expect("error").kind, "aborted");
    assert_eq!(probe.death_created_ms, Some(2000));
}

#[test]
fn turn_probe_t7_unfinished_new_assistant_supersedes() {
    // T7: aborted + user + ассистент без finish (новый ход идёт)
    // → superseded: ход пошёл, ошибка позади; живая молчащая сессия
    // паркуется, часовую тишину возврат не обнуляет.
    let probe = turn_probe_of(&[
        probe_asst(4000, None, None),
        probe_user(3000),
        probe_idle("failed", 2000, Some(("aborted", None, "Step interrupted"))),
        probe_asst(
            1000,
            Some("error"),
            Some(("aborted", None, "Step interrupted")),
        ),
    ]);
    assert!(probe.superseded);
    assert!(!probe.returnable_turn());
    assert!(probe.error.is_some(), "ошибка видна для подписи парковки");
}

#[test]
fn turn_probe_t8_no_idle_no_errors_is_empty() {
    // T8: без idle/ошибок → пусто.
    let probe = turn_probe_of(&[probe_user(2000), probe_asst(1000, Some("stop"), None)]);
    assert!(probe.error.is_none());
    assert!(probe.idle_outcome.is_none());
    assert!(!probe.returnable_turn());
    assert!(turn_probe_of(&[]).error.is_none());
}

#[test]
fn turn_probe_t9_error_under_five_users_is_found() {
    // T9: ошибка под пятью user-записями → найдена (глубина скана 25),
    // death_created_ms её записи.
    let mut tail: Vec<serde_json::Value> = (0..5).map(|i| probe_user(9000 - i * 1000)).collect();
    tail.push(probe_idle(
        "failed",
        1000,
        Some(("aborted", None, "Execution was interrupted repeatedly")),
    ));
    tail.push(probe_asst(500, Some("error"), Some(("aborted", None, "x"))));
    let probe = turn_probe_of(&tail);
    assert!(probe.returnable_turn(), "ошибка не выпала из окна скана");
    assert_eq!(probe.death_created_ms, Some(1000));
}

#[tokio::test]
async fn turn_probe_op_uses_probe_limit_and_parses_tail() {
    // Интеграция op (#2793): GET хвоста с лимитом пробы 25 (не
    // poll_limit=5), разбор T1-формы.
    let tail = serde_json::json!({
        "data": [
            probe_idle("failed", 2000, Some(("aborted", None, "interrupted repeatedly"))),
            probe_asst(1000, None, None)
        ]
    })
    .to_string();
    let (base, hits) = stub_multi(vec![("HTTP/1.1 200 OK", tail)]);
    let probe = client(&base)
        .last_turn_probe("ses1")
        .await
        .expect("probe op")
        .expect("probe");
    assert!(probe.returnable_turn());
    let hits = hits.lock().unwrap();
    assert!(
        hits.iter().any(|h| h.contains("limit=25&order=desc")),
        "глубина скана пробы отдельной константой адаптера: {hits:?}"
    );
}

#[test]
fn turn_error_classifier_matrix_2793() {
    // Матрица классификатора (#2793, слово владельца вариант B): да —
    // прерванные формы и транзиент провайдера; нет — auth/no-route/
    // quota (парковка владельцу), исключения важнее 5xx.
    let err = |kind: &str, status: Option<u16>, message: &str| TurnError {
        kind: kind.to_string(),
        status,
        message: message.to_string(),
    };
    for e in [
        err("aborted", None, "Step interrupted"),
        err("Aborted", None, ""),
        err("provider.api", None, "Execution was interrupted repeatedly"),
        err("", None, "this session will not be resumed"),
    ] {
        assert!(e.is_interrupted(), "interrupted да: {e:?}");
    }
    for e in [
        err("provider.api", Some(503), ""),
        err("provider.api", Some(529), ""),
        err("provider.api", Some(429), ""),
        err(
            "provider.transport",
            None,
            "Timed out waiting for response headers",
        ),
        err("provider.overloaded", None, ""),
        err("provider.api", None, "model overloaded, retry"),
        err("provider.rate-limit", None, "usage limit"),
        err("provider.quota", Some(429), ""),
        err("provider.api", None, "Request timed out"),
    ] {
        assert!(e.is_transient(), "transient да: {e:?}");
    }
    for e in [
        err("provider.auth", Some(401), ""),
        err("provider.api", Some(503), "invalid credential"),
        err("provider.no-route", Some(503), ""),
        err("provider.api", Some(503), "model unavailable"),
        err("provider.quota", Some(402), "Billing verification failed"),
        err("provider.quota", Some(503), ""),
        err("provider.api", Some(400), "bad request"),
    ] {
        assert!(!e.is_interrupted(), "не interrupted: {e:?}");
        assert!(!e.is_transient(), "не transient (исключение/прочее): {e:?}");
    }
    // Композиция: no-route при 503 — не returnable даже без superseded.
    let probe = uwuwu_usecase::TurnProbe {
        error: Some(err("provider.no-route", Some(503), "")),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(1),
    };
    assert!(!probe.returnable_turn());
}

#[test]
fn message_activity_reads_live_203_shape() {
    // живой прод-ответ 17.11 (сессия #1202, хвост order=desc):
    // idle-событие несёт только time.created, assistant —
    // created/firstToken/streamed/completed; time.updated НЕТ —
    // чтение по updated давало вечное None, гася сталл-детект
    let idle = serde_json::json!({
        "id": "msg_a", "type": "idle", "outcome": "succeeded",
        "time": { "created": 1794872146623u64 }
    });
    assert_eq!(message_activity_ms(&idle), Some(1794872146623));
    let assistant = serde_json::json!({
        "id": "msg_b", "type": "assistant",
        "time": {
            "created": 1794872138576u64, "firstToken": 1794872139843u64,
            "streamed": 1794872146589u64, "completed": 1794872146593u64
        }
    });
    assert_eq!(message_activity_ms(&assistant), Some(1794872146593));
    // легаси-форма с updated — по-прежнему читается
    let legacy = serde_json::json!({ "time": { "updated": 42u64, "created": 1u64 } });
    assert_eq!(message_activity_ms(&legacy), Some(42));
}

#[test]
fn latest_meaningful_skips_service_events() {
    // #1206 Common-1: служебные события (idle и пр.) поверх финального
    // ответа не делают завершённую сессию busy
    let tail = serde_json::json!([
        { "type": "idle" },
        { "type": "assistant", "finish": "stop" }
    ]);
    assert!(latest_meaningful_is_assistant(tail.as_array().unwrap()));
    // сверху промпт — сессия занята обработкой
    let tail = serde_json::json!([
        { "type": "user" },
        { "type": "assistant", "finish": "stop" }
    ]);
    assert!(!latest_meaningful_is_assistant(tail.as_array().unwrap()));
    // только служебные — данных нет, консервативно busy
    let tail = serde_json::json!([{ "type": "idle" }]);
    assert!(!latest_meaningful_is_assistant(tail.as_array().unwrap()));
}

#[test]
fn liveness_maps_statuses() {
    assert_eq!(liveness_of_status(reqwest::StatusCode::OK), Liveness::Alive);
    assert_eq!(
        liveness_of_status(reqwest::StatusCode::NOT_FOUND),
        Liveness::Dead
    );
    assert_eq!(
        liveness_of_status(reqwest::StatusCode::BAD_REQUEST),
        Liveness::Dead
    );
    assert_eq!(
        liveness_of_status(reqwest::StatusCode::BAD_GATEWAY),
        Liveness::Unknown
    );
}

#[test]
fn session_scoped_delivery_classifies_dead_vs_transient() {
    // #1288: 404/400 — финальный dead-session класс (карта liveness);
    // прочие неуспехи — временный Session, ретрай легитимен
    use uwuwu_usecase::UsecaseError;
    assert!(OpencodeClient::check_session(reqwest::StatusCode::OK, "prompt s").is_ok());
    let lost =
        OpencodeClient::check_session(reqwest::StatusCode::NOT_FOUND, "prompt s").unwrap_err();
    assert!(matches!(lost, UsecaseError::SessionNotFound(_)));
    let lost400 =
        OpencodeClient::check_session(reqwest::StatusCode::BAD_REQUEST, "prompt s").unwrap_err();
    assert!(matches!(lost400, UsecaseError::SessionNotFound(_)));
    let transient =
        OpencodeClient::check_session(reqwest::StatusCode::BAD_GATEWAY, "prompt s").unwrap_err();
    assert!(
        matches!(transient, UsecaseError::Session(_)),
        "не 404/400 — временный класс, не dead-session"
    );
    // класс виден агенту в тексте (gherr-стиль ADR-110)
    assert!(lost.to_string().contains("dead-session"));
}

#[test]
fn html_gate_response_detects_content_type_and_body_sniff() {
    // #1160: text/html в заголовке — детект независимо от тела
    assert!(html_gate_response(Some("text/html; charset=utf-8"), ""));
    // снифф тела без заголовка: doctype и <html>, case-insensitive
    assert!(html_gate_response(None, "  <!DOCTYPE HTML><html>"));
    assert!(html_gate_response(None, "<HTML>\n"));
    // JSON / пустое тело / plain-text — не HTML (легитимные пути)
    assert!(!html_gate_response(Some("application/json"), "{\"a\":1}"));
    assert!(!html_gate_response(None, ""));
    assert!(!html_gate_response(None, "502 Bad Gateway"));
    // Low дельты #1160: классифицирующий заголовок отключает снифф —
    // plain-text (экспорт), начинающийся с HTML-документа, не Err
    assert!(!html_gate_response(
        Some("text/plain"),
        "<!doctype html><html><body>экспорт</body></html>"
    ));
}

fn page_item(id: &str, directory: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "agent": null,
        "location": { "directory": directory },
        "time": { "created": 1, "updated": 2 },
        "outcome": null,
        "tokens": { "input": 3, "output": 4 }
    })
}

fn parsed_with_time(busy: serde_json::Value, idle: serde_json::Value) -> bool {
    let mut item = page_item("s", "/x");
    item["time"]["busy"] = busy;
    item["time"]["idle"] = idle;
    // #1547: живость теперь читается по updated, фикстура свежая к now.
    item["time"]["updated"] = serde_json::json!(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64);
    parse_session_page(&serde_json::json!({ "data": [item] }), 1)
        .0
        .remove(0)
        .busy
}

#[test]
fn session_page_busy_semantics() {
    // #1231: busy ⟺ time.busy > time.idle — ход в полёте (Started
    // пишет time.busy, idle-финал пишет time.idle). outcome — атрибут
    // последнего завершённого хода, живость не выражает.
    // #409/#1547: зомби-гард по свежести time.updated, не по возрасту
    // флага busy (фикстуры динамические от now: статичные ms протухают).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // ход в полёте: Started есть (минуту назад), idle ещё не ставился
    assert!(parsed_with_time(
        serde_json::json!(now - 60_000),
        serde_json::Value::Null
    ));
    // завершённый ход: idle позже Started — слот свободен
    assert!(!parsed_with_time(
        serde_json::json!(now - 120_000),
        serde_json::json!(now - 60_000)
    ));
    // корень бага #1231: второй ход поверх финала (outcome непуст) —
    // Started позже последнего idle, сессия держит кап
    assert!(parsed_with_time(
        serde_json::json!(now - 60_000),
        serde_json::json!(now - 3_600_000)
    ));
    // без события Started — не busy (ручная/легаси-сессия)
    assert!(!parsed_with_time(
        serde_json::Value::Null,
        serde_json::json!(now - 60_000)
    ));
    // событий нет вовсе — не busy (page_item без time.busy/idle)
    assert!(!parsed_with_time(
        serde_json::Value::Null,
        serde_json::Value::Null
    ));
}

#[test]
fn session_page_full_page_yields_next_cursor() {
    // полная страница + непустой cursor.next → продолжение пагинации
    let resp = serde_json::json!({
        "data": [page_item("a", "/x"), page_item("b", "/y")],
        "cursor": { "next": "c2" }
    });
    let (page, next) = parse_session_page(&resp, 2);
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].directory, "/x");
    assert_eq!(page[0].total_tokens, 7);
    assert_eq!(next.as_deref(), Some("c2"));
}

#[test]
fn session_page_partial_page_terminates_even_with_cursor() {
    // неполная страница — конец: opencode ставит cursor.next и на
    // исчерпанном списке (живая проба 17.11)
    let resp = serde_json::json!({
        "data": [page_item("a", "/x")],
        "cursor": { "next": "stale-cursor" }
    });
    let (page, next) = parse_session_page(&resp, 2);
    assert_eq!(page.len(), 1);
    assert_eq!(next, None);
}

#[test]
fn session_page_cursor_shapes() {
    // пустой/отсутствующий курсор на полной странице — конец
    let empty_next = serde_json::json!({
        "data": [page_item("a", "/x")],
        "cursor": { "next": "" }
    });
    assert_eq!(parse_session_page(&empty_next, 1).1, None);
    let no_cursor = serde_json::json!({ "data": [page_item("a", "/x")] });
    assert_eq!(parse_session_page(&no_cursor, 1).1, None);
    // data-обёртка отсутствует (plain array) — тоже парсится
    let plain = serde_json::json!([page_item("a", "/x")]);
    assert_eq!(parse_session_page(&plain, 1).0.len(), 1);
    // сессия без location — вне раскладки (пустая директория)
    let no_loc = serde_json::json!([serde_json::json!({ "id": "z" })]);
    let (page, _) = parse_session_page(&no_loc, 1);
    assert_eq!(page[0].directory, "");
}

#[test]
fn session_page_parent_axis_matches_live_form() {
    // #2291/#2320: живая форма kisa 2.5.1 — parentID строкой только
    // у дочерних; у корневых ключа нет. Мутант «парсер вернул None
    // для дочерней» обязан краснеть здесь. Змеиный запасной ключ
    // остаётся легаси-запасом.
    let mut child = page_item("child", "/x");
    child["parentID"] = serde_json::json!("ses_parent");
    let mut snake = page_item("snake", "/x");
    snake["parent_id"] = serde_json::json!("ses_parent2");
    let root = page_item("root", "/x");
    let resp = serde_json::json!({ "data": [child, snake, root] });
    let (page, _) = parse_session_page(&resp, 10);
    assert_eq!(page.len(), 3);
    assert_eq!(
        page[0].parent_id.as_deref(),
        Some("ses_parent"),
        "дочерняя: parentID-строка доходит до SessionInfo"
    );
    assert_eq!(page[1].parent_id.as_deref(), Some("ses_parent2"));
    assert_eq!(page[2].parent_id, None, "корневая: ключа нет — None");
}

#[test]
fn base_trims_trailing_slash() {
    let c = OpencodeClient::new("https://x.y/".into(), "p".into(), None);
    assert_eq!(c.base, "https://x.y");
}

#[test]
fn gate_cookie_accepted() {
    // кука с ascii-значением проходит в хедеры без паники
    let c = OpencodeClient::new(
        "https://x.y".into(),
        "p".into(),
        Some("oc_gate=g77a99dcff9257cb30992ef970d7e8d1668d1130f".into()),
    );
    assert_eq!(c.base, "https://x.y");
}

/// Стаб-сервер: один canned-ответ на любой запрос (TcpListener в
/// потоке, без новых дев-депов — прецедент tg.rs). Запрос читается
/// целиком (заголовки + тело по Content-Length) — иначе ранний close
/// даёт RST и reqwest падает на отправке.
fn stub_server(status: &'static str, content_type: &'static str, body: &'static str) -> String {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        use std::io::Write;
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut data = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => data.extend_from_slice(&buf[..n]),
            }
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let cl: usize = data[..pos]
                    .split(|b| *b == b'\n')
                    .find_map(|line| {
                        String::from_utf8_lossy(line)
                            .to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                if data.len() >= pos + 4 + cl {
                    break;
                }
            }
        }
        let resp = format!(
            "{status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
    });
    format!("http://127.0.0.1:{port}")
}

const GATE_STUB_BODY: &str =
    "<!doctype html><html lang=\"ru\"><title>OpenCode — доступ</title></html>";

#[tokio::test]
async fn list_sessions_gate_html_stub_is_error_not_empty_list() {
    // #1160: без-cookie заглушка гейта (200 + text/html) сегодня
    // молча даёт Ok(пусто) — CUP видит 0, гард спавна проходит
    // насквозь; контракт: Err (strict-скан → hold)
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    let res = c.list_sessions().await;
    assert!(
        res.is_err(),
        "HTML-заглушка не должна выглядеть как пустой список: {res:?}"
    );
}

#[tokio::test]
async fn liveness_gate_html_200_stub_is_unknown_not_alive() {
    // #1160: 200-HTML-проба — «проба не удалась», не Alive
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert_eq!(c.liveness("ses_x").await, Liveness::Unknown);
}

#[tokio::test]
async fn liveness_gate_html_404_stub_is_unknown_not_dead() {
    // #1160: 404-вариант заглушки (файл index.html отсутствует на VPS)
    // — прямой симптом «Dead на живых сессиях»; контракт: Unknown
    let base = stub_server(
        "HTTP/1.1 404 Not Found",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert_eq!(c.liveness("ses_x").await, Liveness::Unknown);
}

#[tokio::test]
async fn prompt_gate_html_stub_is_error_delivery_retries_next_tick() {
    // #1160: «успешный» промпт на заглушке писал seen-маркер — коммент
    // терялся навсегда; контракт: Err (seen не пишется, повтор доставки)
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    let res = c.prompt("ses_x", "Wakeup").await;
    assert!(
        res.is_err(),
        "HTML-заглушка не должна выглядеть как доставка: {res:?}"
    );
}

#[tokio::test]
async fn liveness_json_404_stays_dead() {
    // регресс: легитимный 404-JSON от опенкода (сессия снесена) —
    // по-прежнему Dead, снифф его не задевает
    let base = stub_server(
        "HTTP/1.1 404 Not Found",
        "application/json",
        "{\"errors\":[]}",
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert_eq!(c.liveness("ses_gone").await, Liveness::Dead);
}

#[tokio::test]
async fn last_activity_ms_gate_html_stub_is_error_stall_logic_not_blind() {
    // #1160, пин тестировщика: GET /message на заглушке — сталл-логике
    // нужен Err («проба не удалась»), а не Ok(None) «активности нет»:
    // слепой сталл-детект — соседний класс «всё пусто/всё ок»
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    let res = c.last_activity_ms("ses_x").await;
    assert!(
        res.is_err(),
        "HTML-заглушка не должна выглядеть как отсутствие активности: {res:?}"
    );
}

// ——— #1823: проба живых фоновых джобов — pathname и семантика ———

/// Живой ответ исполнителя (форма openapi 2.4.3, Jobs.Shell/CodeMode):
/// running shell + codemode — оба держат подавление, вид не важен.
fn jobs_live_body(started_shell: u64, started_codemode: u64) -> String {
    serde_json::json!({
        "data": [
            { "kind": "shell", "id": "job_sh", "sessionID": "ses_x",
              "status": "running", "title": "cargo test",
              "time": { "started": started_shell },
              "shellID": "sh_1", "command": "cargo test --workspace" },
            { "kind": "codemode", "id": "job_cm", "sessionID": "ses_x",
              "status": "running", "title": "execute",
              "time": { "started": started_codemode } }
        ]
    })
    .to_string()
}

#[tokio::test]
async fn background_busy_running_shell_and_codemode_returns_youngest_age() {
    // вид джоба не фильтруется: shell + codemode — оба running;
    // возраст — младшего (max started, uwuwu#3009): долгоживущий джоб
    // рядом с молодым не отключает подавление сталла.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let (base, _hits) = stub_multi(vec![(
        "HTTP/1.1 200 OK",
        jobs_live_body(now_ms - 96 * 60_000, now_ms - 15 * 60_000),
    )]);
    let c = OpencodeClient::new(base, "p".into(), None);
    let age = c.background_busy("ses_x").await.unwrap();
    let age_ms = age.expect("running-джобы есть — Some");
    assert!(
        (14 * 60_000..=16 * 60_000).contains(&age_ms),
        "возраст младшего ~15 мин: {age_ms}"
    );
}

#[tokio::test]
async fn background_busy_fixture_shape_parses() {
    // фикстура живой формы — контракт адаптер↔форма под тестом
    let body = include_str!("../../tests/fixtures/job_fixture.json");
    let base = stub_server("HTTP/1.1 200 OK", "application/json", body);
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.unwrap().is_some(),
        "живая выдача с running shell+codemode — Some"
    );
}

#[tokio::test]
async fn background_busy_empty_returns_none() {
    let base = stub_server("HTTP/1.1 200 OK", "application/json", "{\"data\":[]}");
    let c = OpencodeClient::new(base, "p".into(), None);
    assert_eq!(
        c.background_busy("ses_x").await.unwrap(),
        None,
        "джобов нет — тихий None, не Err"
    );
}

#[tokio::test]
async fn background_busy_500_is_err_not_none() {
    // неуспех — Err (деградация гейта к прежней механике), не None
    let base = stub_server(
        "HTTP/1.1 500 Internal Server Error",
        "application/json",
        "{}",
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.is_err(),
        "500 не должен выглядеть как отсутствие джобов"
    );
}

#[tokio::test]
async fn background_busy_session_not_found_is_err() {
    // сессия удалена между сканами — Err, прежняя механика
    let base = stub_server(
        "HTTP/1.1 404 Not Found",
        "application/json",
        "{\"_tag\":\"SessionNotFoundError\",\"sessionID\":\"ses_x\"}",
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.is_err(),
        "404 не должен выглядеть как отсутствие джобов"
    );
}

#[tokio::test]
async fn background_busy_unexpected_shape_is_err() {
    // дрейф формы (нет массива data) — Err, не тихий None
    let base = stub_server("HTTP/1.1 200 OK", "application/json", "{\"jobs\":[]}");
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.is_err(),
        "неожиданная форма не должна выглядеть как отсутствие джобов"
    );
}

#[tokio::test]
async fn background_busy_missing_started_is_err() {
    // джоб без time.started — возраст не вычислить: Err, не угадываем
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "application/json",
        "{\"data\":[{\"kind\":\"shell\",\"status\":\"running\"}]}",
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.is_err(),
        "джоб без started не должен молча подавлять сталл"
    );
}

#[tokio::test]
async fn background_busy_mixed_shape_is_err() {
    // #1823, ревью Low: смешанная выдача (один джоб со started,
    // второй без) — Err целиком, а не max по валидным: джоб без
    // started может быть младшим, возраст был бы занижен
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "application/json",
        "{\"data\":[{\"kind\":\"shell\",\"status\":\"running\",\"time\":{\"started\":1}},{\"kind\":\"video\",\"status\":\"running\"}]}",
    );
    let c = OpencodeClient::new(base, "p".into(), None);
    assert!(
        c.background_busy("ses_x").await.is_err(),
        "частичный started не должен давать частичный возраст"
    );
}

// ——— #1221: компакт-ручки клиента — pathname и семантика ———

fn assistant_msg(input: u64) -> serde_json::Value {
    serde_json::json!({
        "type": "assistant",
        "tokens": {
            "input": input, "output": 100, "reasoning": 10,
            "cache": { "read": 50, "write": 5 }
        },
        "time": { "created": 1_000 }
    })
}

fn catalog_entry(provider: &str, id: &str, context: u64) -> serde_json::Value {
    serde_json::json!({
        "providerID": provider, "modelID": id,
        "limit": { "context": context }
    })
}

fn client(base: &str) -> OpencodeClient {
    OpencodeClient::new(base.to_string(), "p".into(), None)
}

#[tokio::test]
async fn compact_posts_native_endpoint_pathname() {
    let (base, hits) = stub_multi(vec![("HTTP/1.1 200 OK", "{}".into())]);
    client(&base)
        .compact_session("ses1")
        .await
        .expect("compact");
    assert_eq!(
        hits.lock().expect("hits").as_slice(),
        ["POST /api/session/ses1/compact"],
        "нативный эндпоинт, одиночный /api-префикс (класс двойного — ADR-082)"
    );
}

#[tokio::test]
async fn compact_http_error_is_err() {
    let (base, hits) = stub_multi(vec![("HTTP/1.1 500 Internal Server Error", "{}".into())]);
    assert!(client(&base).compact_session("ses1").await.is_err());
    assert_eq!(hits.lock().expect("hits").len(), 1);
}

#[tokio::test]
async fn compact_404_is_session_class_not_loss() {
    // #1993: компакция — адмиссия, не session-scoped доставка. 404
    // обязан идти в UsecaseError::Session (счётчик отказов границы),
    // а не в SessionNotFound (маршрутизация потери сессии).
    let (base, hits) = stub_multi(vec![("HTTP/1.1 404 Not Found", "{}".into())]);
    let err = client(&base)
        .compact_session("ses1")
        .await
        .expect_err("404 — отказ компакции");
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "404 компакции — класс Session, не loss: {err}"
    );
    assert_eq!(hits.lock().expect("hits").len(), 1);
}

// ——— #1857: проба маркера незавершённой компакции ———

#[tokio::test]
async fn compaction_marker_probe_reads_running_compaction_head() {
    // форма живой схемы исполнителя (opencode 2.4.3,
    // Session.Message.Compaction.Running): type compaction,
    // status running, reason manual, time только created
    let head = serde_json::json!([{
        "id": "msg_c", "type": "compaction",
        "status": "running", "reason": "manual",
        "time": { "created": 1_700_000_000_000u64 }
    }])
    .to_string();
    let (base, hits) = stub_multi(vec![("HTTP/1.1 200 OK", head)]);
    let ms = client(&base)
        .compaction_running_ms("ses1")
        .await
        .expect("probe")
        .expect("маркер виден");
    assert_eq!(ms, 1_700_000_000_000);
    assert_eq!(
        hits.lock().expect("hits").as_slice(),
        ["GET /api/session/ses1/message?limit=1&order=desc"],
        "хвост limit=1 desc — свежайшее сообщение"
    );
}

#[tokio::test]
async fn compaction_marker_probe_data_wrapped_shape() {
    // data-обёртка opencode 2.3+ (пин #1254): без неё вечное Ok(None)
    let head = serde_json::json!({
        "data": [{
            "id": "msg_c", "type": "compaction",
            "status": "running", "reason": "auto",
            "time": { "created": 42u64 }
        }]
    })
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", head)]);
    assert_eq!(
        client(&base)
            .compaction_running_ms("ses1")
            .await
            .expect("probe"),
        Some(42)
    );
}

#[tokio::test]
async fn compaction_marker_probe_ignores_completed_and_other_types() {
    // завершённая компакция — ходы свободны, маркера нет
    let completed = serde_json::json!({
        "data": [{
            "id": "msg_c", "type": "compaction",
            "status": "completed", "reason": "manual",
            "summary": "## Objective", "time": { "created": 7u64 }
        }]
    })
    .to_string();
    // свежайшее сообщение — не компакция (assistant-ответ поверх)
    let assistant_head = serde_json::json!({
        "data": [{
            "id": "msg_a", "type": "assistant",
            "finish": "stop",
            "time": { "created": 9u64, "completed": 12u64 }
        }]
    })
    .to_string();
    // упавшая компакция — не running
    let failed = serde_json::json!({
        "data": [{
            "id": "msg_c", "type": "compaction",
            "status": "failed", "reason": "auto",
            "time": { "created": 5u64 }
        }]
    })
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", completed)]);
    assert_eq!(
        client(&base)
            .compaction_running_ms("ses1")
            .await
            .expect("probe"),
        None,
        "завершённая компакция — не маркер"
    );
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", assistant_head)]);
    assert_eq!(
        client(&base)
            .compaction_running_ms("ses1")
            .await
            .expect("probe"),
        None,
        "свежайшее сообщение не компакция — не маркер"
    );
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", failed)]);
    assert_eq!(
        client(&base)
            .compaction_running_ms("ses1")
            .await
            .expect("probe"),
        None,
        "упавшая компакция — не маркер"
    );
    // команда в полёте — реальный сосед маркера в хвосте (2.4.3
    // Session.Message.Shell несёт верхнеуровневый status:
    // running|exited|timeout|killed): фильтр по type обязан её
    // отсечь — «любой running» это не компакция (ревью Common-2)
    let shell_running = serde_json::json!({
        "data": [{
            "id": "msg_s", "type": "shell", "status": "running",
            "command": "cargo test", "time": { "created": 11u64 }
        }]
    })
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", shell_running)]);
    assert_eq!(
        client(&base)
            .compaction_running_ms("ses1")
            .await
            .expect("probe"),
        None,
        "running у shell-сообщения — не компакция (фильтр по type)"
    );
}

#[tokio::test]
async fn compaction_marker_probe_gate_html_stub_is_error_not_none() {
    // #1160-класс: заглушка гейта не выглядит как «маркера нет» —
    // сталл-логике нужен Err, слепой вердикт недопустим
    let base = stub_server(
        "HTTP/1.1 200 OK",
        "text/html; charset=utf-8",
        GATE_STUB_BODY,
    );
    let res = client(&base).compaction_running_ms("ses_x").await;
    assert!(
        res.is_err(),
        "HTML-заглушка не должна выглядеть как отсутствие маркера: {res:?}"
    );
}

#[tokio::test]
async fn compaction_marker_head_without_time_is_err_not_none() {
    // ревью #1857 Low-3: голова compaction/running без читаемого
    // времени — «маркер есть, проба недостоверна» (Err → ProbeFailed),
    // не Ok(None) «маркера нет» — иначе та самая ложная парковка
    let head = serde_json::json!([{
        "id": "msg_c", "type": "compaction",
        "status": "running", "reason": "manual"
    }])
    .to_string();
    let (base, _hits) = stub_multi(vec![("HTTP/1.1 200 OK", head)]);
    let res = client(&base).compaction_running_ms("ses1").await;
    assert!(
        res.is_err(),
        "маркер без времени не должен выглядеть как отсутствие маркера: {res:?}"
    );
}

#[tokio::test]
async fn context_usage_pct_from_tail_and_catalog() {
    let tail = serde_json::json!([assistant_msg(900)]).to_string();
    let catalog = serde_json::json!([catalog_entry("p", "m", 2000)]).to_string();
    let (base, hits) = stub_multi(vec![
        ("HTTP/1.1 200 OK", tail),
        ("HTTP/1.1 200 OK", catalog),
    ]);
    let m = ModelRef::new("p", "m");
    let pct = client(&base)
        .context_usage_pct("s", &m)
        .await
        .expect("probe")
        .expect("measured");
    // (900+100+10+50+5)/2000 = 53.25%
    assert!((pct - 53.25).abs() < 1e-9, "pct = {pct}");
    assert_eq!(
        hits.lock().expect("hits").as_slice(),
        [
            "GET /api/session/s/message?limit=10&order=desc",
            "GET /api/model"
        ],
        "хвост затем каталог, оба с одиночным /api"
    );
}

#[tokio::test]
async fn no_assistant_turn_means_unmeasured_without_catalog_call() {
    let tail = serde_json::json!([{
        "type": "user", "time": { "created": 1_000 }
    }])
    .to_string();
    let (base, hits) = stub_multi(vec![("HTTP/1.1 200 OK", tail)]);
    let m = ModelRef::new("p", "m");
    let got = client(&base)
        .context_usage_pct("s", &m)
        .await
        .expect("probe");
    assert_eq!(got, None);
    assert_eq!(hits.lock().expect("hits").len(), 1, "каталог не нужен");
}

#[tokio::test]
async fn model_limit_cached_across_calls() {
    let tail = serde_json::json!([assistant_msg(900)]).to_string();
    let catalog = serde_json::json!([catalog_entry("p", "m", 2000)]).to_string();
    let (base, hits) = stub_multi(vec![
        ("HTTP/1.1 200 OK", tail.clone()),
        ("HTTP/1.1 200 OK", catalog),
        ("HTTP/1.1 200 OK", tail),
    ]);
    let m = ModelRef::new("p", "m");
    let c = client(&base);
    let first = c
        .context_usage_pct("s", &m)
        .await
        .expect("probe")
        .expect("measured");
    let second = c
        .context_usage_pct("s", &m)
        .await
        .expect("probe")
        .expect("measured");
    assert_eq!(first, second);
    let h = hits.lock().expect("hits");
    assert_eq!(
        h.iter().filter(|l| l.ends_with("/model")).count(),
        1,
        "лимит берётся из кэша: /model ровно один раз"
    );
    assert_eq!(h.len(), 3);
}

#[tokio::test]
async fn model_absence_cached_forever() {
    // перманентное отсутствие модели в каталоге — Ok(None) кэшируется
    // навсегда (фиксация ревью круга 1 ADR-082): повторные вызовы
    // каталог не дёргают
    let tail = serde_json::json!([assistant_msg(900)]).to_string();
    let catalog = serde_json::json!([catalog_entry("other", "x", 1000)]).to_string();
    let (base, hits) = stub_multi(vec![
        ("HTTP/1.1 200 OK", tail.clone()),
        ("HTTP/1.1 200 OK", catalog),
        ("HTTP/1.1 200 OK", tail),
    ]);
    let m = ModelRef::new("p", "m");
    let c = client(&base);
    assert_eq!(c.context_usage_pct("s", &m).await.expect("probe"), None);
    assert_eq!(c.context_usage_pct("s", &m).await.expect("probe"), None);
    let h = hits.lock().expect("hits");
    assert_eq!(h.iter().filter(|l| l.ends_with("/model")).count(), 1);
}

#[tokio::test]
async fn model_catalog_transport_error_not_cached() {
    // transient-сбой каталога — Err без кэша: следующий вызов
    // ретраит /model (фиксация ревью круга 1 ADR-082)
    let tail = serde_json::json!([assistant_msg(900)]).to_string();
    let catalog = serde_json::json!([catalog_entry("p", "m", 2000)]).to_string();
    let (base, hits) = stub_multi(vec![
        ("HTTP/1.1 200 OK", tail.clone()),
        ("HTTP/1.1 500 Internal Server Error", "{}".into()),
        ("HTTP/1.1 200 OK", tail),
        ("HTTP/1.1 200 OK", catalog),
    ]);
    let m = ModelRef::new("p", "m");
    let c = client(&base);
    assert!(
        c.context_usage_pct("s", &m).await.is_err(),
        "transient — Err"
    );
    assert!(
        c.context_usage_pct("s", &m).await.expect("probe").is_some(),
        "ретрай следующим вызовом"
    );
    let h = hits.lock().expect("hits");
    assert_eq!(h.iter().filter(|l| l.ends_with("/model")).count(), 2);
}

#[tokio::test]
async fn refused_send_is_typed_transport_with_structured_cause() {
    // #1980, срез 0: единственный продюсер класса ExecutorTransport —
    // reqwest::send(). Закрытый порт даёт connect-ошибку без инфраструктуры.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let url = format!("http://127.0.0.1:{port}/api/session");

    let raw = reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .expect_err("закрытый порт");
    assert_eq!(transport_error_kind(&raw), "connect");
    assert!(
        !transport_error_source(&raw).is_empty(),
        "причина из цепи cause видна structured-полем"
    );

    let err = client(&format!("http://127.0.0.1:{port}"))
        .list_sessions()
        .await
        .expect_err("транспортный отказ");
    assert!(
        matches!(err, UsecaseError::ExecutorTransport(_)),
        "send-ошибка — транспортный класс, не логический Session: {err}"
    );
}

//! Тестерский e2e (#2270): главные пути склейки на проводе живого
//! стенда — объектная квитанция `task_create`, `comment_id` в квитанции
//! комментария и `reply_to` по database_id, гарды (композит в создании,
//! метка Attachment:), канал `content_blob` секции, границы истории
//! тела, дескрипторы каталога и `docs_edit` по якорю.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test mcp_2270_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, spawn_stand, StandOptions, BEARER};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

async fn raw(http: &reqwest::Client, port: u16, method: &str, params: Value) -> Value {
    let resp = http
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("Authorization", format!("Bearer {BEARER}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .expect("MCP POST");
    resp.json().await.expect("MCP JSON")
}

/// Вызов тула: (is_error, текст). Ошибки на проводе — isError: true.
async fn call(http: &reqwest::Client, port: u16, tool: &str, args: Value) -> (bool, String) {
    let body = raw(
        http,
        port,
        "tools/call",
        json!({ "name": tool, "arguments": args }),
    )
    .await;
    let is_error = body["result"]["isError"].as_bool().unwrap_or(false);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (is_error, text)
}

fn parse_comment_id(receipt: &str) -> u64 {
    let tail = receipt
        .split("comment_id: ")
        .nth(1)
        .expect("comment_id в квитанции");
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().expect("comment_id — число")
}

#[tokio::test]
async fn mcp_2270_paths_over_the_wire() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("mcp-2270-stand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");
    let dump = |ctx: &str| format!("{ctx}\n{}", log_tail(&server_log));

    // --- Каталог на проводе: 33 тула, docs_edit есть, формы объявлены.
    let listed = raw(&http, stand.port, "tools/list", json!({})).await;
    let tools = listed["result"]["tools"]
        .as_array()
        .expect("tools/list")
        .clone();
    let by_name = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("тул {name} в каталоге"))
            .clone()
    };
    assert_eq!(tools.len(), 33, "каталог вырос на docs_edit: {listed}");
    let create_desc = by_name("task_create");
    assert!(
        create_desc["description"]
            .as_str()
            .unwrap_or_default()
            .contains("{number, status, project, url, kind, text}"),
        "дескриптор task_create объявляет объект: {create_desc}"
    );
    let export_desc = by_name("session_export");
    let export_text = export_desc["description"].as_str().unwrap_or_default();
    assert!(
        export_text.contains("{info, messages}") && export_text.contains("no data envelope"),
        "дескриптор session_export не врёт про data: {export_text}"
    );
    assert!(
        export_desc["inputSchema"]["properties"]["compact"].is_object(),
        "session_export принимает compact: {export_desc}"
    );
    assert!(
        by_name("docs_edit")["inputSchema"]["properties"]["old"].is_object(),
        "docs_edit в каталоге с якорем"
    );
    assert!(
        by_name("task_body_section")["inputSchema"]["properties"]["content_blob"].is_object(),
        "content_blob у секции в схеме"
    );
    let get_props = by_name("task_get")["inputSchema"]["properties"].clone();
    assert!(
        get_props["history"].is_object()
            && get_props["after"].is_object()
            && get_props["limit"].is_object(),
        "history/after/limit у task_get в схеме: {get_props}"
    );

    // --- Создание: объектная квитанция формы A, тело приземлилось.
    let deadline = Instant::now() + Duration::from_secs(90);
    let (number, receipt) = loop {
        let (is_error, text) = call(
            &http,
            stand.port,
            "task_create",
            json!({
                "project": "stand",
                "title": "стенд квитанций 2270",
                "body": "## Постановка\n\nпервая версия\n\n## План\n\nстарая секция\n"
            }),
        )
        .await;
        if !is_error {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(n) = v["number"].as_u64() {
                    break (n, v);
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "стенд не поднялся: {text}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    assert_eq!(receipt["status"], "Analys", "статус в квитанции: {receipt}");
    assert_eq!(receipt["project"], "stand", "проект в квитанции: {receipt}");
    assert_eq!(receipt["kind"], "full", "глубина в квитанции: {receipt}");
    assert!(
        receipt["url"]
            .as_str()
            .is_some_and(|u| u.starts_with("http")),
        "url issue в квитанции: {receipt}"
    );
    assert!(
        receipt["text"]
            .as_str()
            .is_some_and(|t| t.contains("created")),
        "человекочитаемая строка сохранена: {receipt}"
    );
    let (err, card) = call(
        &http,
        stand.port,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(
        !err && card.contains("первая версия"),
        "тело приземлилось: {card}"
    );
    let base_hash = card
        .lines()
        .find_map(|l| l.strip_prefix("body_hash: "))
        .expect("body_hash в карточке")
        .to_string();

    // Дубль заголовка — отказ, а не вторая строка.
    let (err, text) = call(
        &http,
        stand.port,
        "task_create",
        json!({ "project": "stand", "title": "стенд квитанций 2270", "body": "## Постановка\n\nдубль\n" }),
    )
    .await;
    assert!(err, "дубль title отказывает: {text}");
    assert!(
        !text.contains("\"number\""),
        "дубль не отдаёт number: {text}"
    );

    // --- Гард композита на пути создания (#2270 п. 6): карточка в
    // середине тела — отказ; целая копия на границе срезается (#1632).
    let embedded =
        "## Постановка\n\nтело\n\n--- fm ---\nbranch: x\npr: y\nbody_hash: abc\n\nпродолжение\n";
    let (err, text) = call(
        &http,
        stand.port,
        "task_create",
        json!({ "project": "stand", "title": "стенд композита 2270", "body": embedded }),
    )
    .await;
    assert!(err, "композит в создании отказывает: {text}");
    assert!(
        text.contains("new task body"),
        "отказ называет носитель без номера: {text}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        "task_create",
        json!({ "project": "stand", "title": "стенд границы 2270", "body": card }),
    )
    .await;
    assert!(
        !err,
        "целая карточка на границе срезается, не отказывает: {text}"
    );

    // --- Комментарий: comment_id в квитанции, reply_to по нему, карточка.
    let (err, receipt) = call(
        &http,
        stand.port,
        "task_comment",
        json!({ "project": "stand", "number": number, "text": "первый комментарий стенда\n" }),
    )
    .await;
    assert!(!err, "комментарий: {receipt}");
    assert!(
        receipt.contains(&format!("comment posted to #{number}")),
        "прежняя фраза: {receipt}"
    );
    let comment_id = parse_comment_id(&receipt);
    assert!(
        receipt.contains("url: http"),
        "url комментария в квитанции: {receipt}"
    );

    let (err, text) = call(
        &http,
        stand.port,
        "task_comment",
        json!({
            "project": "stand", "number": number,
            "reply_to": comment_id.to_string(),
            "text": "ответ по database_id\n"
        }),
    )
    .await;
    assert!(!err, "reply_to по database_id: {text}");
    let (err, card) = call(
        &http,
        stand.port,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(!err, "карточка: {card}");
    assert!(
        card.contains(&format!("comment_id: {comment_id}")),
        "database_id в карточке у показанного комментария: {card}"
    );
    assert!(
        card.contains("> первый комментарий стенда"),
        "reply_to резолвится в цитату: {card}"
    );

    // Незнакомый числовой якорь — громкий отказ, комментарий не встал.
    let (err, text) = call(
        &http,
        stand.port,
        "task_comment",
        json!({ "project": "stand", "number": number, "reply_to": "424242424", "text": "сирота\n" }),
    )
    .await;
    assert!(err, "незнакомый database_id отказывает: {text}");
    assert!(
        text.contains("reply_to 424242424"),
        "отказ называет якорь: {text}"
    );

    // --- Гард вложений: Attachment: без URL — отказ; с URL — проходит.
    let (err, text) = call(
        &http,
        stand.port,
        "task_comment",
        json!({ "project": "stand", "number": number, "text": "Attachment:out/report.png\n" }),
    )
    .await;
    assert!(err, "Attachment: ловится без URL: {text}");
    let (err, text) = call(
        &http,
        stand.port,
        "task_comment",
        json!({
            "project": "stand", "number": number,
            "text": "Attachment: https://stand.invalid/report.png\n"
        }),
    )
    .await;
    assert!(!err, "Attachment: с URL проходит: {text}");

    // --- Секция: ровно один источник на проводе. Счастливый blob-путь
    // стенд не гоняет (S3 не сконфигурирован — blob_put честно отказывает
    // «blob is not configured»); его happy-path пинит процессный тест
    // task_body_section_content_blob_roundtrip.
    let (err, text) = call(
        &http,
        stand.port,
        "task_body_section",
        json!({
            "project": "stand", "number": number, "section": "План",
            "content": "inline", "content_blob": "blobs/stand/1/section.md", "base_hash": base_hash
        }),
    )
    .await;
    assert!(
        err && text.contains("not both"),
        "два источника — отказ: {text}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        "task_body_section",
        json!({ "project": "stand", "number": number, "section": "План", "base_hash": base_hash }),
    )
    .await;
    assert!(err, "ни одного источника — отказ: {text}");
    let (err, text) = call(
        &http,
        stand.port,
        "task_body_section",
        json!({
            "project": "stand", "number": number, "section": "План",
            "content_blob": "blobs/stand/1/section.md", "base_hash": base_hash
        }),
    )
    .await;
    assert!(
        err,
        "content_blob без сконфигурированного стора — отказ, не запись: {text}"
    );
    let (err, card) = call(
        &http,
        stand.port,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(
        !err && card.contains("старая секция"),
        "секция неизменна после отказов: {card}"
    );

    // --- История: границы аргументов и окно.
    for (args, why) in [
        (
            json!({ "project": "stand", "number": number, "history": true, "limit": 0 }),
            "limit 0",
        ),
        (
            json!({ "project": "stand", "number": number, "history": true, "limit": 51 }),
            "limit 51",
        ),
        (
            json!({ "project": "stand", "number": number, "history": true, "after": "не дата" }),
            "битый after",
        ),
    ] {
        let (err, text) = call(&http, stand.port, "task_get", args).await;
        assert!(err, "{why} отказывает: {text}");
    }
    let (err, text) = call(
        &http,
        stand.port,
        "task_body",
        json!({ "project": "stand", "number": number, "body": "## Постановка\n\nвторая версия\n\n## План\n\nновая секция из блоба\n" }),
    )
    .await;
    assert!(!err, "правка тела: {text}");
    let (err, card) = call(
        &http,
        stand.port,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true }),
    )
    .await;
    assert!(!err, "history: {card}");
    assert!(
        card.contains("--- body history ---"),
        "блок истории: {card}"
    );
    assert!(card.contains("truncated: no"), "окно без усечения: {card}");
    assert!(
        card.contains("-первая версия") && card.contains("+вторая версия"),
        "diff на проводе: {card}"
    );
    // Граница after в будущем — пустое окно, а не ошибка.
    let (err, card) = call(
        &http,
        stand.port,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true, "after": "2999-01-01T00:00:00Z" }),
    )
    .await;
    assert!(!err, "after в будущем: {card}");
    assert!(
        card.contains("shown 0 of 0"),
        "пустое окно после after: {card}"
    );

    // --- session_export: compact не с молчаливой интерпретацией.
    let (err, text) = call(
        &http,
        stand.port,
        "session_export",
        json!({ "session": "ses_missing_2270", "compact": "yes" }),
    )
    .await;
    assert!(
        err && text.contains("compact"),
        "compact строкой — отказ: {text}"
    );

    // --- docs_edit на проводе: фрагмент, нет якоря, no-op.
    let slug = "Experience/platform/Правка2270стенд";
    let (err, text) = call(
        &http,
        stand.port,
        "docs_write",
        json!({ "slug": slug, "content": "# Док\n\n## Раздел А\n\nстарый фрагмент\n\n## Раздел Б\n\nне трогать\n" }),
    )
    .await;
    assert!(!err, "seed дока: {text}\n{}", dump("docs"));
    let (err, receipt) = call(
        &http,
        stand.port,
        "docs_edit",
        json!({ "slug": slug, "old": "старый фрагмент", "new": "новый фрагмент" }),
    )
    .await;
    assert!(!err, "docs_edit: {receipt}");
    assert!(
        receipt.contains("replacements: 1"),
        "квитанция docs_edit: {receipt}"
    );
    let (err, doc) = call(&http, stand.port, "docs_read", json!({ "slug": slug })).await;
    assert!(
        !err && doc.contains("новый фрагмент") && doc.contains("## Раздел Б\n\nне трогать"),
        "фрагмент заменён, сосед цел: {doc}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        "docs_edit",
        json!({ "slug": slug, "old": "отсутствует", "new": "x" }),
    )
    .await;
    assert!(
        err && text.contains("anchor-not-found"),
        "нет якоря — отказ: {text}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        "docs_edit",
        json!({ "slug": slug, "old": "новый фрагмент", "new": "новый фрагмент" }),
    )
    .await;
    assert!(err && text.contains("no-op"), "no-op — отказ: {text}");

    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

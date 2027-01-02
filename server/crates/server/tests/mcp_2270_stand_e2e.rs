//! Тестерский e2e (#2270): главные пути склейки на проводе живого
//! стенда — объектная квитанция `task_create`, `comment_id` в квитанции
//! комментария и `reply_to` по database_id, гарды (композит в создании,
//! метка Attachment:), канал `content_blob` секции, границы и окно
//! истории тела, дескрипторы каталога, `docs_edit` по якорю (вкл.
//! множественный якорь и replace_all), успешные пути `session_export`
//! в обоих режимах и CRLF-таблица fm на `docs_append`.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test mcp_2270_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, spawn_stand, stand_dir, StandOptions};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

async fn raw(http: &reqwest::Client, port: u16, token: &str, method: &str, params: Value) -> Value {
    let resp = http
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("Authorization", format!("Bearer {token}"))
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
async fn call(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    tool: &str,
    args: Value,
) -> (bool, String) {
    let body = raw(
        http,
        port,
        token,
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

/// Пара «до→после» из квитанции docs_edit: метка, затем два числа.
fn receipt_pair(receipt: &str, label: &str) -> (u64, u64) {
    let tail = receipt
        .split(&format!("{label} "))
        .nth(1)
        .unwrap_or_else(|| panic!("{label} в квитанции: {receipt}"));
    let mut parts = tail.split('→');
    let take = |s: &str| -> u64 {
        let digits: String = s
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse().expect("число в квитанции")
    };
    (
        take(parts.next().expect("первое число пары")),
        take(parts.next().expect("второе число пары")),
    )
}

/// Хеши до/после из квитанции docs_edit (40 hex каждый, разные).
fn receipt_hashes(receipt: &str) -> (String, String) {
    let tail = receipt
        .split("doc_hash ")
        .nth(1)
        .unwrap_or_else(|| panic!("doc_hash в квитанции: {receipt}"));
    let mut parts = tail.split('→');
    // #2839: после хэша квитанция может нести fm-хвост (`; lastmod …`) —
    // хэш берётся первым токеном до пробела или `;`.
    let first_token = |s: &str| {
        s.split(|c: char| c.is_whitespace() || c == ';')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    (
        first_token(parts.next().expect("хеш до")),
        first_token(parts.next().expect("хеш после")),
    )
}

/// Заголовки записей блока истории: у каждой записи штамп формата
/// YYYY-MM-DDTHH:MM:SSZ и редактор; штампы строго возрастают по окну,
/// пометка earliest — только у первой записи полного окна.
fn assert_history_headers(card: &str, expected: usize, earliest_first: bool) {
    let block = card
        .split("--- body history ---")
        .nth(1)
        .unwrap_or_else(|| panic!("блок истории в карточке: {card}"));
    let lines: Vec<&str> = block.lines().collect();
    let mut headers: Vec<&str> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if *line == "---" {
            headers.push(
                lines
                    .get(index + 1)
                    .unwrap_or_else(|| panic!("запись истории без заголовка: {card}")),
            );
        }
    }
    assert_eq!(
        headers.len(),
        expected,
        "число записей истории в окне: {card}"
    );
    let mut prev_stamp = String::new();
    for (index, header) in headers.iter().enumerate() {
        let mut tokens = header.split_whitespace();
        let stamp = tokens.next().expect("штамп записи истории");
        let editor = tokens.next().expect("редактор записи истории");
        let bytes = stamp.as_bytes();
        let separators_ok = stamp.len() == 20
            && [
                (4, b'-'),
                (7, b'-'),
                (10, b'T'),
                (13, b':'),
                (16, b':'),
                (19, b'Z'),
            ]
            .iter()
            .all(|(at, want)| bytes.get(*at) == Some(want));
        let digits_ok = stamp
            .chars()
            .enumerate()
            .all(|(at, c)| matches!(at, 4 | 7 | 10 | 13 | 16 | 19) || c.is_ascii_digit());
        let well_formed = separators_ok && digits_ok;
        assert!(well_formed, "штамп записи — ISO UTC: {header}");
        assert_eq!(editor, "mock", "редактор каждой записи истории: {header}");
        assert!(
            prev_stamp.as_str() < stamp,
            "штампы по возрастанию: {header}"
        );
        prev_stamp = stamp.to_string();
        if index == 0 && earliest_first {
            assert!(
                header.ends_with("(earliest recorded)"),
                "первая запись полного окна — earliest recorded: {header}"
            );
        } else {
            assert!(
                !header.contains("(earliest recorded)"),
                "earliest recorded только у старейшей правки истории: {header}"
            );
        }
    }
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
    let dir = stand_dir("mcp-2270-stand");
    // CRLF-сиды вики стенда (#2226): memory-носитель кладёт документы
    // дословно из UWUWU_MOCK_DOCS — единственный путь на проводе
    // получить хранимый документ с CRLF-шапкой (docs_write её
    // нормализует канонической веткой).
    let crlf_seeds = json!({
        "Experience/platform/CrlfValid2270":
            "---\r\ntitle: CRLF\r\nlastmod: 2026-01-01T00:00:00+09:00\r\n---\r\n\r\nтело CRLF\r\n",
        "Experience/platform/CrlfKeyless2270":
            "---\r\nпросто текст\r\n---\r\n\r\nтело без ключей\r\n",
        "Experience/platform/CrlfThematic2270":
            "---\r\n\r\nтекст после разрыва\r\n",
    })
    .to_string();
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_DOCS", &crlf_seeds)],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");
    let dump = |ctx: &str| format!("{ctx}\n{}", log_tail(&server_log));

    // --- Каталог на проводе: 42 тула (пин поверхности в tools.rs; синхронизацию держит кросс-пин descriptors_are_the_real_surface, #2643), docs_edit есть, формы объявлены.
    let listed = raw(&http, stand.port, &stand.token, "tools/list", json!({})).await;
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
    assert_eq!(tools.len(), 42, "контракт поверхности каталога: {listed}");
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
    let session_desc = export_desc["inputSchema"]["properties"]["session"]["description"]
        .as_str()
        .unwrap_or_default();
    assert!(
        session_desc.contains("unique prefix") && session_desc.contains("ambiguous"),
        "дескриптор session_export объявляет префиксную семантику (#2429): {session_desc}"
    );
    assert!(
        by_name("docs_edit")["inputSchema"]["properties"]["old"].is_object(),
        "docs_edit в каталоге с якорем"
    );
    assert!(
        by_name("docs_insert_row")["inputSchema"]["properties"]["id_class"].is_object()
            && by_name("docs_insert_row")["inputSchema"]["properties"]["row"].is_object(),
        "docs_insert_row в каталоге с классом и шаблоном (#2614)"
    );
    assert!(
        by_name("secret_confirm")["inputSchema"]["properties"]["id"].is_object(),
        "secret_confirm в каталоге с резервом по id (#2621)"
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

    // --- Создание: готовность ждём по tools/list (без мутаций), затем
    // один create — регрессия формы не маскируется дублем заголовка.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let ready = raw(&http, stand.port, &stand.token, "tools/list", json!({})).await;
        if ready["result"]["tools"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "стенд не поднялся\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let (is_error, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_create",
        json!({
            "project": "stand",
            "title": "стенд квитанций 2270",
            "body": "## Постановка\n\nпервая версия\n\n## План\n\nстарая секция\n"
        }),
    )
    .await;
    assert!(!is_error, "create: {text}");
    let receipt: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("квитанция create — JSON-объект ({e}): {text}"));
    let number = receipt["number"]
        .as_u64()
        .unwrap_or_else(|| panic!("number в квитанции create: {text}"));
    assert_eq!(receipt["status"], "Analys", "статус в квитанции: {receipt}");
    assert_eq!(receipt["project"], "stand", "проект в квитанции: {receipt}");
    assert_eq!(receipt["kind"], "full", "глубина в квитанции: {receipt}");
    assert!(
        receipt["url"]
            .as_str()
            .is_some_and(|u| u.contains(&format!("/issues/{number}"))),
        "url issue именно этой строки в квитанции: {receipt}"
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
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(
        !err && card.contains("первая версия"),
        "тело приземлилось: {card}"
    );
    // Дубль заголовка — отказ, а не вторая строка.
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_create",
        json!({ "project": "stand", "title": "стенд квитанций 2270", "body": "## Постановка\n\nдубль\n" }),
    )
    .await;
    assert!(err, "дубль title отказывает: {text}");
    assert!(
        text.contains("duplicates forbidden"),
        "отказ дубля называет ветку, а не чужую причину: {text}"
    );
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
        &stand.token,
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
        &stand.token,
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
        &stand.token,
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
        receipt.contains(&format!("#issuecomment-{comment_id}")),
        "url комментария именно этого id в квитанции: {receipt}"
    );

    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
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
        &stand.token,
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
        &stand.token,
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
        &stand.token,
        "task_comment",
        json!({ "project": "stand", "number": number, "text": "Attachment:out/report.png\n" }),
    )
    .await;
    assert!(err, "Attachment: ловится без URL: {text}");
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_comment",
        json!({
            "project": "stand", "number": number,
            "text": "Attachment: https://stand.invalid/report.png\n"
        }),
    )
    .await;
    assert!(!err, "Attachment: с URL проходит: {text}");

    // base_hash секции берём свежим чтением: промежуточные вызовы выше
    // тело не меняли, но опора на давний снимок хрупка по построению.
    let (err, fresh) = call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(!err, "свежая карточка для base_hash: {fresh}");
    let base_hash = fresh
        .lines()
        .find_map(|l| l.strip_prefix("body_hash: "))
        .expect("body_hash в свежей карточке")
        .to_string();

    // --- Секция: ровно один источник на проводе. Счастливый blob-путь
    // стенд не гоняет (S3 не сконфигурирован — blob_put честно отказывает
    // «blob is not configured»); его happy-path пинит процессный тест
    // task_body_section_content_blob_roundtrip.
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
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
        &stand.token,
        "task_body_section",
        json!({ "project": "stand", "number": number, "section": "План", "base_hash": base_hash }),
    )
    .await;
    assert!(
        err && text.contains("content") && text.contains("absent"),
        "ни одного источника — отказ с веткой отсутствия content: {text}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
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
        &stand.token,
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
        let (err, text) = call(&http, stand.port, &stand.token, "task_get", args).await;
        assert!(err, "{why} отказывает: {text}");
    }
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_body",
        json!({ "project": "stand", "number": number, "body": "## Постановка\n\nвторая версия\n\n## План\n\nновая секция из блоба\n" }),
    )
    .await;
    assert!(!err, "правка тела 2: {text}");
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_body",
        json!({ "project": "stand", "number": number, "body": "## Постановка\n\nтретья версия\n\n## План\n\nновая секция из блоба\n" }),
    )
    .await;
    assert!(!err, "правка тела 3: {text}");
    let (err, card) = call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true }),
    )
    .await;
    assert!(!err, "history: {card}");
    assert!(
        card.contains("--- body history ---"),
        "блок истории: {card}"
    );
    assert!(
        card.contains("history: shown 3 of 3 edits; truncated: no"),
        "точный заголовок полного окна: {card}"
    );
    assert_history_headers(&card, 3, true);
    let pos = |needle: &str| {
        card.find(needle)
            .unwrap_or_else(|| panic!("{needle} в истории: {card}"))
    };
    assert!(
        pos("-первая версия") < pos("+вторая версия")
            && pos("+вторая версия") < pos("-вторая версия")
            && pos("-вторая версия") < pos("+третья версия"),
        "порядок по возрастанию на проводе: {card}"
    );
    assert!(
        pos("(earliest recorded)") < pos("-первая версия"),
        "earliest-запись первой: {card}"
    );
    // Окно limit=2: новейшие две, предшественник — база диффа старейшей
    // показанной; earliest recorded нет (старейшая показана — не она).
    let (err, win) = call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true, "limit": 2 }),
    )
    .await;
    assert!(!err, "history limit=2: {win}");
    assert!(
        win.contains("history: shown 2 of 3 edits; truncated: yes"),
        "заголовок окна limit=2: {win}"
    );
    assert!(
        win.contains("-первая версия")
            && win.contains("+вторая версия")
            && win.contains("-вторая версия")
            && win.contains("+третья версия"),
        "предшественник окна — база диффа: {win}"
    );
    assert_history_headers(&win, 2, false);
    let wpos = |needle: &str| {
        win.find(needle)
            .unwrap_or_else(|| panic!("{needle} в окне: {win}"))
    };
    assert!(
        wpos("-первая версия") < wpos("-вторая версия"),
        "окно по возрастанию: {win}"
    );
    // Граница after в будущем — пустое окно, а не ошибка.
    let (err, card) = call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true, "after": "2999-01-01T00:00:00Z" }),
    )
    .await;
    assert!(!err, "after в будущем: {card}");
    assert!(
        card.contains("history: shown 0 of 0 edits; truncated: no"),
        "пустое окно после after: {card}"
    );

    // --- session_export: успешные пути обоих режимов на проводе.
    // Сессию создаёт мок-исполнитель стенда; его экспорт отдаёт живую
    // форму {info, messages} под data-обёрткой с reasoning-деталями.
    let created_session = http
        .post(format!("http://127.0.0.1:{}/api/session", stand.mock_port))
        .header("Authorization", format!("Bearer {}", stand.token))
        .json(&json!({ "agent": "tester", "title": "стенд экспорта 2270" }))
        .send()
        .await
        .expect("создание сессии мока");
    let created_session: Value = created_session.json().await.expect("сессия мока — JSON");
    let session_id = created_session["data"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("id сессии мока: {created_session}"))
        .to_string();
    let (err, full) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": session_id }),
    )
    .await;
    assert!(!err, "полный экспорт: {full}");
    let full_json: Value = serde_json::from_str(&full)
        .unwrap_or_else(|e| panic!("полный экспорт — JSON ({e}): {full}"));
    assert!(
        full_json.get("data").is_none(),
        "обёртка data снята на проводе: {full}"
    );
    assert_eq!(full_json["info"]["id"], session_id, "info на месте: {full}");
    assert!(
        full.contains("скрытое-рассуждение-2270") && full.contains("enc-2270"),
        "полный режим отдаёт дамп целиком, reasoning на месте: {full}"
    );
    assert!(
        full.contains(&"x".repeat(2500)) && full.contains(&"y".repeat(3000)),
        "полный режим не урезает длинные строки: {full}"
    );
    let (err, compact) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": session_id, "compact": true }),
    )
    .await;
    assert!(!err, "компактный экспорт: {compact}");
    let compact_json: Value = serde_json::from_str(&compact)
        .unwrap_or_else(|e| panic!("компакт — JSON ({e}): {compact}"));
    assert!(
        compact_json.get("data").is_none(),
        "обёртка data снята и в компакте: {compact}"
    );
    assert!(
        !compact.contains("скрытое-рассуждение-2270")
            && !compact.contains("reasoningEncryptedContent")
            && !compact.contains("enc-2270"),
        "compact выбрасывает reasoning: {compact}"
    );
    assert!(
        compact.contains("[truncated: showing 2000 of 2500 chars]")
            && compact.contains("[truncated: showing 2000 of 3000 chars]"),
        "compact урезает вывод и аргумент с пометкой: {compact}"
    );
    // uwuwu#2977: вывод формы v2 урезан, тело файла заменено меткой.
    assert!(
        compact.contains("[truncated: showing 2000 of 2600 chars]")
            && compact.contains("[omitted in compact: image/png pasted.png, 6 bytes]")
            && !compact.contains("base64,"),
        "compact урезает state.content и заменяет тело файла меткой: {compact}"
    );
    assert!(
        full.contains("data:image/png;base64,c2NyZWVu") && full.contains(&"v".repeat(2600)),
        "полный режим отдаёт тело файла и вывод v2 целиком: {full}"
    );
    assert!(
        compact.contains("\"bash\"") && compact.contains("ответ-2270"),
        "compact сохраняет имя инструмента и тексты: {compact}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": session_id, "compact": "yes" }),
    )
    .await;
    assert!(
        err && text.contains("compact"),
        "compact строкой — отказ: {text}"
    );

    // --- session_export по снесённой сессии (#2496): клейм пишет строку
    // журнала, у мок-исполнителя такой сессии нет (404 на экспорте) —
    // вердикт session_gone успешным ответом вместо isError; неизвестный
    // id — прежний громкий отказ.
    let gone_id = "ses_standgone1234567";
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "task_claim",
        json!({ "number": number, "project": "stand", "session": gone_id }),
    )
    .await;
    assert!(!err, "клейм снесённой сессии: {text}");
    let (err, verdict_text) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": gone_id }),
    )
    .await;
    assert!(!err, "вердикт — успешный ответ, не isError: {verdict_text}");
    let verdict: Value =
        serde_json::from_str(&verdict_text).expect("вердикт — JSON-объект на проводе");
    assert_eq!(verdict["verdict"], "session_gone", "{verdict_text}");
    assert_eq!(verdict["session"], gone_id);
    assert_eq!(verdict["requested"], gone_id);
    assert_eq!(verdict["task"], number, "строка-владелец из клейма");
    assert!(
        verdict["snapshot"].is_null(),
        "снимка дампа нет: {verdict_text}"
    );
    assert!(
        !verdict["executors_404"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "исполнители-404 поименно: {verdict_text}"
    );
    let (err, prefix_verdict) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": "ses_standgone" }),
    )
    .await;
    assert!(!err, "префиксный вердикт: {prefix_verdict}");
    let prefix_verdict: Value =
        serde_json::from_str(&prefix_verdict).expect("префиксный вердикт — JSON");
    assert_eq!(prefix_verdict["verdict"], "session_gone");
    assert_eq!(prefix_verdict["session"], gone_id, "полный id из журнала");
    let (err, unknown_text) = call(
        &http,
        stand.port,
        &stand.token,
        "session_export",
        json!({ "session": "ses_standunknown9876" }),
    )
    .await;
    assert!(
        err && unknown_text.contains("session not found"),
        "неизвестный id — прежний громкий отказ: {unknown_text}"
    );

    // --- docs_edit на проводе: фрагмент, нет якоря, no-op, множественный
    // якорь и replace_all; квитанция — байты/строки/хеши до→после (UC-2).
    let slug = "Experience/platform/Правка2270стенд";
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_write",
        json!({ "slug": slug, "content": "# Док\n\n## Раздел А\n\nстарый фрагмент\n\n## Раздел Б\n\nне трогать\n\nповтор\n\nповтор\n" }),
    )
    .await;
    assert!(!err, "seed дока: {text}\n{}", dump("docs"));
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_edit",
        json!({ "slug": slug, "old": "старый фрагмент", "new": "новый фрагмент" }),
    )
    .await;
    assert!(!err, "docs_edit: {receipt}");
    assert!(
        receipt.contains("replacements: 1"),
        "квитанция docs_edit: {receipt}"
    );
    let (bytes_before, bytes_after) = receipt_pair(&receipt, "bytes");
    let (lines_before, lines_after) = receipt_pair(&receipt, "lines");
    let (hash_before, hash_after) = receipt_hashes(&receipt);
    assert!(
        bytes_before > 0 && lines_before == lines_after && bytes_before != bytes_after,
        "байты и строки до→после в квитанции: {receipt}"
    );
    assert!(
        hash_before.len() == 40
            && hash_after.len() == 40
            && hash_before.chars().all(|c| c.is_ascii_hexdigit())
            && hash_after.chars().all(|c| c.is_ascii_hexdigit())
            && hash_before != hash_after,
        "doc_hash до→после в квитанции: {receipt}"
    );
    // Множественный якорь без replace_all — отказ с числом и строками.
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_edit",
        json!({ "slug": slug, "old": "повтор", "new": "x" }),
    )
    .await;
    assert!(
        err && text.contains("anchor-multi") && text.contains("2 occurrences"),
        "anchor-multi с числом вхождений: {text}"
    );
    assert!(
        text.contains("lines 17, 19"),
        "anchor-multi называет точные номера строк детерминированного сида: {text}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": slug }),
    )
    .await;
    assert!(
        !err && doc.matches("повтор").count() == 2,
        "anchor-multi отказал без записи: {doc}"
    );
    // replace_all проходит: две замены, поля квитанции на месте.
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_edit",
        json!({ "slug": slug, "old": "повтор", "new": "x", "replace_all": true }),
    )
    .await;
    assert!(!err, "replace_all: {receipt}");
    assert!(
        receipt.contains("replacements: 2"),
        "квитанция replace_all: {receipt}"
    );
    let (b_before, b_after) = receipt_pair(&receipt, "bytes");
    let (l_before, l_after) = receipt_pair(&receipt, "lines");
    let (h_before, h_after) = receipt_hashes(&receipt);
    assert!(
        b_after < b_before && l_before == l_after && h_before != h_after,
        "поля квитанции replace_all: {receipt}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": slug }),
    )
    .await;
    assert!(
        !err && doc.contains("новый фрагмент") && doc.contains("## Раздел Б\n\nне трогать"),
        "фрагмент заменён, сосед цел: {doc}"
    );
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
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
        &stand.token,
        "docs_edit",
        json!({ "slug": slug, "old": "новый фрагмент", "new": "новый фрагмент" }),
    )
    .await;
    assert!(err && text.contains("no-op"), "no-op — отказ: {text}");

    // --- docs_insert_row на проводе (#2614, S2b): стенд на драйвере
    // памяти исполняет живую вставку; квитанция несёт выданный ID.
    let islug = "Experience/platform/Insert2614стенд";
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_write",
        json!({ "slug": islug, "content": "# Спека\n\n| ID | Рамка |\n|---|---|\n| UC-1 | а |\n| UC-2 | б |\n" }),
    )
    .await;
    assert!(!err, "seed спеки: {text}\n{}", dump("insert seed"));
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_insert_row",
        json!({ "slug": islug, "anchor": "| UC-2 |", "id_class": "UC", "row": "| {id} | новая |" }),
    )
    .await;
    assert!(!err, "docs_insert_row: {receipt}");
    assert!(
        receipt.contains("inserted UC-3") && receipt.contains("doc_hash"),
        "квитанция с выданным ID: {receipt}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": islug }),
    )
    .await;
    assert!(
        !err && doc.contains("| UC-2 | б |\n| UC-3 | новая |"),
        "строка вставлена после якоря (стенд-память): {doc}"
    );

    // --- fm CRLF на проводе (#2226): сиды вики стенда с CRLF-шапками.
    // Валидная шапка — Refreshed: блок пересобран с LF, тело после
    // закрывающего делимитера сохранено байт-в-байт.
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_append",
        json!({ "slug": "Experience/platform/CrlfValid2270", "line": "новая строка CRLF" }),
    )
    .await;
    assert!(!err, "append в CRLF-док: {receipt}");
    assert!(
        receipt.contains("lastmod refreshed") && !receipt.contains("unreadable"),
        "валидная CRLF-шапка — Refreshed, не Unreadable: {receipt}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": "Experience/platform/CrlfValid2270" }),
    )
    .await;
    assert!(!err, "чтение CRLF-дока: {doc}");
    assert!(
        doc.starts_with("---\ntitle: CRLF\n"),
        "блок шапки пересобран с LF: {doc:?}"
    );
    assert!(
        !doc.contains("lastmod: 2026-01-01"),
        "lastmod освежён: {doc:?}"
    );
    assert!(
        doc.contains("тело CRLF\r\n"),
        "тело после делимитера байт-в-байт: {doc:?}"
    );
    assert!(
        doc.ends_with("новая строка CRLF\n"),
        "строка дописана в конец: {doc:?}"
    );
    // Бесключевая шапка с делимитером — Unreadable без изменений дока;
    // append проходит, дата не тронута, квитанция называет пропуск.
    let keyless_seed = "---\r\nпросто текст\r\n---\r\n\r\nтело без ключей\r\n";
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_append",
        json!({ "slug": "Experience/platform/CrlfKeyless2270", "line": "строка без ключей" }),
    )
    .await;
    assert!(!err, "append в бесключевой CRLF-док: {receipt}");
    assert!(
        receipt.contains("fm block unreadable"),
        "бесключевая CRLF-шапка — Unreadable: {receipt}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": "Experience/platform/CrlfKeyless2270" }),
    )
    .await;
    assert!(
        !err && doc.starts_with(keyless_seed) && doc.ends_with("строка без ключей\n"),
        "док неизменён до дописанной строки: {doc:?}"
    );
    // Тематический разрыв без закрывающего делимитера — NoHeader:
    // fm не изобретён, документ до строки неизменён.
    let thematic_seed = "---\r\n\r\nтекст после разрыва\r\n";
    let (err, receipt) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_append",
        json!({ "slug": "Experience/platform/CrlfThematic2270", "line": "строка после разрыва" }),
    )
    .await;
    assert!(!err, "append после разрыва: {receipt}");
    assert!(
        receipt.contains("no fm header"),
        "тематический разрыв — NoHeader: {receipt}"
    );
    let (err, doc) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": "Experience/platform/CrlfThematic2270" }),
    )
    .await;
    assert!(
        !err && doc.starts_with(thematic_seed) && doc.ends_with("строка после разрыва\n"),
        "док неизменён до дописанной строки: {doc:?}"
    );

    drop(stand);
}

/// Мигрировавший слаг на проводе (#2722): живой док под новым префиксом
/// (сид UWUWU_MOCK_DOCS), append по старому слагу — отказ называет
/// redirect-кандидат по последнему сегменту; дубль-призрак не создан.
#[tokio::test]
async fn docs_append_old_slug_names_migrated_candidate_on_the_wire() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("mcp-2722-stand");
    let seeds = json!({ "Projects/uwuwu/мигрировавшая2722": "# статья\n" }).to_string();
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_DOCS", &seeds)],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_append",
        json!({ "slug": "Experience/cli/мигрировавшая2722", "line": "строка" }),
    )
    .await;
    assert!(err, "append по старому слагу обязан отказать: {text}");
    assert!(
        text.contains("append-nonexistent")
            && text.contains("possibly migrated: Projects/uwuwu/мигрировавшая2722"),
        "redirect-кандидат не назван на проводе: {text}"
    );
    let (err, _) = call(
        &http,
        stand.port,
        &stand.token,
        "docs_read",
        json!({ "slug": "Experience/cli/мигрировавшая2722" }),
    )
    .await;
    assert!(err, "дубль-призрак по старому слагу создан");
    drop(stand);
}

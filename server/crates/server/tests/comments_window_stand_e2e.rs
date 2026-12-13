//! Тестерский e2e (#2331): окно комментариев `task_get` на живом
//! сервере стенда по MCP-проводу — дефолтная карточка, следующее окно
//! без дублей, окно за сотню, старейшее окно, окно за концом ленты,
//! точная граница капа 500 и громкие отказы вне границ. До этой
//! пробы путь окна был запинен только инпроцессно (tools_tests).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test comments_window_stand_e2e
//! Без гейта тест честно возвращается (культура репо); cargo test
//! подхватывает файл автоматически (CI-джоба rust).

mod common;

use common::stand::{
    e2e_enabled, log_tail, mcp_call_full, mcp_raw, spawn_stand, stand_dir, StandOptions,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Номера меток в порядке появления в карточке (нумерация с паддингом
/// метка2331-007 отделяет «1» от «10»).
fn markers_in(card: &str) -> Vec<u32> {
    let mut found: Vec<(usize, u32)> = Vec::new();
    for i in 0..120u32 {
        let needle = format!("метка2331-{i:03}");
        if let Some(at) = card.find(&needle) {
            found.push((at, i));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, i)| i).collect()
}

/// Срез тела карточки: заявленный body_bytes и начало тела после
/// fm-блока (последняя fm-строка — result_bytes, рендер #2373).
/// Та же идиома, что declared_body_start в api tools_tests.
fn declared_body_start(card: &str) -> (usize, usize) {
    let start = card.find("body_bytes: ").expect("fm") + "body_bytes: ".len();
    let line_end = start + card[start..].find('\n').expect("конец строки");
    let declared: usize = card[start..line_end].parse().expect("целое");
    let last = card.find("result_bytes: ").expect("fm несёт result_bytes") + "result_bytes: ".len();
    let fm_end = last + card[last..].find('\n').expect("конец строки result_bytes");
    (declared, fm_end + 2)
}

#[tokio::test]
async fn comments_window_over_the_wire() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("comments-window-2331-stand");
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

    // Дескриптор на проводе рекламирует оба аргумента окна.
    let listed = mcp_raw(&http, stand.port, &stand.token, "tools/list", json!({})).await;
    let get_desc = listed["result"]["tools"]
        .as_array()
        .expect("tools/list")
        .iter()
        .find(|t| t["name"].as_str() == Some("task_get"))
        .expect("task_get в каталоге")
        .clone();
    let props = &get_desc["inputSchema"]["properties"];
    for key in ["comments_offset", "comments_limit"] {
        assert_eq!(
            props[key]["type"].as_str(),
            Some("integer"),
            "{key} объявлен целочисленным: {get_desc}"
        );
    }

    // Готовность каталога — без мутаций, затем один create.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let ready = mcp_raw(&http, stand.port, &stand.token, "tools/list", json!({})).await;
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
    let (is_error, text) = mcp_call_full(
        &http,
        stand.port,
        &stand.token,
        "task_create",
        json!({
            "project": "stand",
            "title": "стенд окна комментариев 2331",
            "body": "## Постановка\n\nтело стенда окна\n"
        }),
    )
    .await;
    assert!(!is_error, "create: {text}");
    let receipt: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("квитанция ({e}): {text}"));
    let number = receipt["number"]
        .as_u64()
        .unwrap_or_else(|| panic!("number в квитанции: {text}"));

    // Лента длиннее сотни: дефолтное окно и честный total видны до неё.
    for i in 0..120u32 {
        let (is_error, text) = mcp_call_full(
            &http,
            stand.port,
            &stand.token,
            "task_comment",
            json!({
                "project": "stand", "number": number,
                "text": format!("метка2331-{i:03}")
            }),
        )
        .await;
        assert!(!is_error, "комментарий {i} (метка2331-{i:03}): {text}");
    }

    async fn get_window(
        http: &reqwest::Client,
        port: u16,
        token: &str,
        number: u64,
        args: Value,
    ) -> (bool, String) {
        let mut full = json!({ "project": "stand", "number": number });
        full.as_object_mut()
            .expect("object")
            .extend(args.as_object().expect("object").clone());
        mcp_call_full(http, port, token, "task_get", full).await
    }

    // Дефолт: прежняя карточка, свежие 10, честный total 120.
    let (is_error, card) = get_window(&http, stand.port, &stand.token, number, json!({})).await;
    assert!(!is_error, "дефолтная карточка: {card}");
    assert!(
        card.contains("--- comments (latest 10 of 120) ---"),
        "заголовок дефолта: {card}"
    );
    assert_eq!(markers_in(&card), (110..120).collect::<Vec<_>>());
    assert_eq!(card.matches("comment_id:").count(), 10, "{card}");
    // Повторный вызов — та же карточка (чтение идемпотентно).
    let (is_error, again) = get_window(&http, stand.port, &stand.token, number, json!({})).await;
    assert!(!is_error && again == card, "повтор дефолта идентичен");

    // Следующее окно: ровно следующие десять, без дублей с первым.
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_offset": 10, "comments_limit": 10 }),
    )
    .await;
    assert!(!is_error, "следующее окно: {card}");
    assert!(
        card.contains("--- comments (shown 10 of 120; offset 10) ---"),
        "заголовок второго окна: {card}"
    );
    assert_eq!(markers_in(&card), (100..110).collect::<Vec<_>>());

    // Окно за сотню через task_get по проводу.
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_offset": 105, "comments_limit": 5 }),
    )
    .await;
    assert!(!is_error, "окно за сотню: {card}");
    assert!(
        card.contains("--- comments (shown 5 of 120; offset 105) ---"),
        "заголовок окна за сотню: {card}"
    );
    assert_eq!(markers_in(&card), vec![10, 11, 12, 13, 14]);

    // Старейшее окно и тело за маркером по-прежнему режется по body_bytes.
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_offset": 115, "comments_limit": 5 }),
    )
    .await;
    assert!(!is_error, "старейшее окно: {card}");
    assert_eq!(markers_in(&card), vec![0, 1, 2, 3, 4]);
    let tail_at = card
        .find("\n\n--- comments (shown 5 of 120; offset 115) ---")
        .expect("заголовок старейшего окна");
    let (declared, body_at) = declared_body_start(&card);
    assert_eq!(card[body_at..tail_at].len(), declared, "тело: {card}");

    // Окно за концом ленты называет границы, а не молчит.
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_offset": 120, "comments_limit": 5 }),
    )
    .await;
    assert!(!is_error, "окно за концом: {card}");
    assert!(
        card.contains("--- comments (shown 0 of 120; offset 120) ---"),
        "граница ленты в заголовке: {card}"
    );

    // Границы приёма comments_limit двусторонни (замечание тест-ревью):
    // ровно 1 показывает один комментарий, ровно 50 на ленте из 120 — пятьдесят.
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_limit": 1 }),
    )
    .await;
    assert!(!is_error, "limit ровно 1 принят: {card}");
    assert!(
        card.contains("--- comments (latest 1 of 120) ---"),
        "заголовок limit=1: {card}"
    );
    assert_eq!(markers_in(&card), vec![119]);
    let (is_error, card) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_limit": 50 }),
    )
    .await;
    assert!(!is_error, "limit ровно 50 принят: {card}");
    assert!(
        card.contains("--- comments (latest 50 of 120) ---"),
        "заголовок limit=50: {card}"
    );
    assert_eq!(markers_in(&card), (70..120).collect::<Vec<_>>());
    assert_eq!(card.matches("comment_id:").count(), 50, "{card}");

    // Точная граница капа: конец окна 500 — ещё можно; 501 — отказ.
    let (is_error, text) = get_window(
        &http,
        stand.port,
        &stand.token,
        number,
        json!({ "comments_offset": 490, "comments_limit": 10 }),
    )
    .await;
    assert!(!is_error, "конец окна ровно 500 допустим: {text}");
    assert!(
        text.contains("--- comments (shown 0 of 120; offset 490) ---"),
        "пустое окно у капа называет total: {text}"
    );
    for (args, needle) in [
        (
            json!({ "comments_offset": 491, "comments_limit": 10 }),
            "500",
        ),
        (json!({ "comments_limit": 51 }), "1..=50"),
        (json!({ "comments_limit": 0 }), "1..=50"),
        (json!({ "comments_offset": -1 }), ">= 0"),
        (json!({ "comments_limit": 2.5 }), "comments_limit"),
    ] {
        let (is_error, text) =
            get_window(&http, stand.port, &stand.token, number, args.clone()).await;
        assert!(is_error, "окно вне границ отказывает: {args} -> {text}");
        assert!(
            text.contains(needle),
            "отказ называет «{needle}»: {args} -> {text}"
        );
    }
    println!(
        "2331-прогон по проводу: дефолт, окна 10/105/115, конец, кап 500/501 — все ветки пройдены"
    );
}

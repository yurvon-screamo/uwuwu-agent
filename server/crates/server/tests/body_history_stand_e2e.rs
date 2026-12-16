//! E2E стенда (#2270, п. 2): дельта тела одним вызовом `task_get` с
//! `history: true` на живом сервере стенда (memory-hub пишет после-образы
//! в историю мока тем же путём, что живой носитель — userContentEdits).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test body_history_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, stand_dir, StandOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::test]
async fn body_history_delta_over_the_wire() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("body-history-stand");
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

    // Создание с ретраями до готовности сервера: квитанция — JSON-объект
    // с полем number (форма A #2270).
    let deadline = Instant::now() + Duration::from_secs(90);
    let number = loop {
        let created = mcp_call(
            &http,
            stand.port,
            &stand.token,
            "task_create",
            json!({
                "project": "stand",
                "title": "стенд истории тела 2270",
                "body": "## Постановка\n\nпервая версия\n"
            }),
        )
        .await;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&created) {
            if let Some(n) = v["number"].as_u64() {
                break n;
            }
        }
        assert!(
            Instant::now() < deadline,
            "стенд не поднялся\n{created}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_body",
        json!({ "project": "stand", "number": number, "body": "## Постановка\n\nвторая версия\n" }),
    )
    .await;
    mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_body",
        json!({ "project": "stand", "number": number, "body": "## Постановка\n\nтретья версия\n" }),
    )
    .await;

    let plain = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number }),
    )
    .await;
    assert!(
        !plain.contains("--- body history ---"),
        "без history блока нет: {plain}"
    );

    let card = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "project": "stand", "number": number, "history": true }),
    )
    .await;
    assert!(
        card.contains("--- body history ---\n"),
        "блок истории на проводе: {card}\n{}",
        log_tail(&server_log)
    );
    assert!(
        card.contains("history: shown 3 of 3 edits; truncated: no"),
        "заголовок окна: {card}"
    );
    assert!(
        card.contains("-первая версия") && card.contains("+вторая версия"),
        "diff первой пары: {card}"
    );
    assert!(
        card.contains("-вторая версия") && card.contains("+третья версия"),
        "diff второй пары: {card}"
    );
    // Тело карточки по-прежнему режется между body_bytes и комментариями.
    assert!(
        card.contains("третья версия"),
        "текущее тело в карточке: {card}"
    );

    // #2637: лёгкий носитель на проводе — task_list несёт ту же метку,
    // что строка «(earliest recorded)» полной истории, одной строкой
    // в сотни знаков вместо построчного diff.
    let earliest = card
        .lines()
        .find(|l| l.contains("(earliest recorded)"))
        .expect("метка earliest recorded в истории")
        .split_whitespace()
        .next()
        .expect("метка — первый токен")
        .to_string();
    let list = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_list",
        json!({ "project": "stand" }),
    )
    .await;
    let rows: serde_json::Value = serde_json::from_str(&list)
        .unwrap_or_else(|e| panic!("task_list не JSON-массив: {e}: {list}"));
    let row = rows
        .as_array()
        .expect("rows — массив")
        .iter()
        .find(|r| r["number"] == json!(number))
        .expect("строка в списке");
    assert_eq!(
        row["body_first_edit_at"],
        json!(earliest),
        "поле task_list равно метке «(earliest recorded)»: {row}"
    );
    assert!(
        row.to_string().len() < 1000,
        "строка task_list — сотни знаков, не diff: {row}"
    );

    // Стенд не удаляет каталог сам — тест убирает свой стенд.
    drop(stand);
}

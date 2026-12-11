//! E2E стенда (#2270, п. 2): дельта тела одним вызовом `task_get` с
//! `history: true` на живом сервере стенда (memory-hub пишет после-образы
//! в историю мока тем же путём, что живой носитель — userContentEdits).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test body_history_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::test]
async fn body_history_delta_over_the_wire() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("body-history-stand-{}", std::process::id()));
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

    // Стенд не удаляет каталог сам — тест убирает свой стенд.
    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

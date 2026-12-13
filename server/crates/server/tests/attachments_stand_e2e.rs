//! Тестерский e2e (#2374): нативные вложения на проводе живого стенда
//! (memory-носитель, без PG/S3): каталог тулов, громкий отказ
//! `attachment_put` без настроенного контура, вечный GET неизвестного
//! id без куки — 404. Happy-path с носителем пинят процессные тесты
//! (`attachment_tools_tests`, `ui_attachments_tests`) и PG-контракт.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test attachments_stand_e2e

mod common;

use common::stand::{
    e2e_enabled, mcp_call_full as call, mcp_raw as raw, spawn_stand, stand_dir, StandOptions,
};
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn attachments_tools_over_the_wire_refuse_loudly_without_store() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("attachments-2374-stand");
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

    // --- Каталог на проводе: три attach-тула объявлены со схемами.
    let listed = raw(&http, stand.port, &stand.token, "tools/list", json!({})).await;
    let tools = listed["result"]["tools"]
        .as_array()
        .expect("tools/list")
        .clone();
    for name in ["attachment_put", "attachment_confirm", "attachment_get"] {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("тул {name} в каталоге: {listed}"));
        assert!(
            tool["inputSchema"]["properties"].is_object(),
            "схема {name}: {tool}"
        );
    }
    let put = tools
        .iter()
        .find(|t| t["name"].as_str() == Some("attachment_put"))
        .expect("attachment_put");
    for prop in ["filename", "data_base64", "size", "number"] {
        assert!(
            put["inputSchema"]["properties"][prop].is_object(),
            "attachment_put.{prop}: {put}"
        );
    }

    // --- Без живого контура (нет PG/S3, нет public_base_url): data-put
    // отказывает isError-громко с именем недостающего — не пишет объект
    // и не отдаёт вечный URL.
    let (err, text) = call(
        &http,
        stand.port,
        &stand.token,
        "attachment_put",
        json!({ "filename": "shot.png", "data_base64": "iVBORw==" }),
    )
    .await;
    assert!(err, "data-put без контура отказывает: {text}");
    assert!(
        text.contains("public_base_url")
            || text.contains("set the variables")
            || text.contains("not configured"),
        "отказ называет недостающее: {text}"
    );
    assert!(
        !text.contains("/attachments/"),
        "отказ не отдаёт URL: {text}"
    );

    // --- Вечный GET без куки: валидный uuid без носителя и битая форма —
    // оба 404 на проводе (доступность отдачи не маскируется под 200/401).
    for uri in [
        "/attachments/3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b",
        "/attachments/not-a-uuid",
    ] {
        let resp = http
            .get(format!("http://127.0.0.1:{}{uri}", stand.port))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .expect("GET attachment");
        assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND, "{uri}");
    }

    drop(stand);
}

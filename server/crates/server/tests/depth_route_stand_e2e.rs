//! E2E среза глубины (#2163): маршрут строки на живом тике.
//!
//! Две сиды: 910 — строка с укороченной глубиной (`classes=lite`), 911 —
//! полная строка-контроль. Мок-исполнитель в agent-режиме проходит стадии
//! как настоящий агент: дев ведёт строку в Result review, ревьюер результата
//! пробует approve → Testing. У полной строки переход легален (тестер держит
//! раунд целиком — `MOCK_VERDICTS=test:hold`, строка остаётся в Testing),
//! у укороченной сервер отклоняет переход по канону: тест-контур закрыт,
//! тестер по такой строке не спавнится. Отказ виден в логе мока
//! (`mock.mcp_rejected`) — это отказ носителя через живой MCP-транспорт.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test depth_route_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions, BEARER};
use serde_json::json;
use std::time::{Duration, Instant};

/// 910 — укороченная глубина lite, 911 — полная строка (контроль тика).
const SEED: &str = "stand:910:In Progress:high:0:classes=lite;stand:911:In Progress:high:0";

/// Статус из первой строки карточки: «#910 тайтл — Result review».
fn status_of(card: &str) -> String {
    card.lines()
        .next()
        .and_then(|l| l.split_once("— "))
        .map(|(_, s)| s.trim().to_string())
        .unwrap_or_default()
}

async fn card(http: &reqwest::Client, port: u16, number: u64) -> String {
    mcp_call(
        http,
        port,
        BEARER,
        "task_get",
        json!({ "number": number, "project": "stand" }),
    )
    .await
}

#[tokio::test]
async fn short_depth_row_stays_out_of_the_test_contour() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("depth-route-stand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[
                ("MOCK_MODE", "agent"),
                ("MOCK_MCP_URL", "http://127.0.0.1:{port}"),
                ("MOCK_MCP_TOKEN", BEARER),
                ("MOCK_MCP_PROJECT", "stand"),
                ("MOCK_VERDICTS", "test:hold"),
            ],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", SEED)],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let port = stand.port;
    let server_log = stand.dir.join("server.log");
    let mock_log = stand.dir.join("mock.log");

    // Контроль: полная строка тем же тиком входит в тест-контур и стоит там
    // (тестер держит раунд) — стенд живой, маршрут открыт.
    let deadline = Instant::now() + Duration::from_secs(120);
    let full = loop {
        let card = card(&http, port, 911).await;
        if status_of(&card) == "Testing" {
            break card;
        }
        assert!(
            Instant::now() < deadline,
            "контрольная полная строка не вошла в Testing\n{card}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    assert!(full.contains("depth: full"), "контроль идёт Полной: {full}");

    // Укороченная строка: доходит до Result review и остаётся там.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let card = card(&http, port, 910).await;
        let status = status_of(&card);
        if status == "Result review" {
            break;
        }
        assert!(
            status != "Testing" && status != "Testing review",
            "укороченная строка вошла в тест-контур: {card}"
        );
        assert!(
            Instant::now() < deadline,
            "укороченная строка не дошла до Result review\n{card}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    // Отказ пришёл от носителя через живой MCP-транспорт.
    let mock = std::fs::read_to_string(&mock_log).unwrap_or_default();
    assert!(
        mock.contains("\"event\":\"mock.mcp_rejected\"") && mock.contains("test contour is closed"),
        "ревьюер получил отказ канона на Testing\n{}",
        log_tail(&mock_log)
    );
    // Статус не сдвинулся и через паузу: тест-контур закрыт, тестер не спавнится.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let card = card(&http, port, 910).await;
    assert_eq!(
        status_of(&card),
        "Result review",
        "укороченная строка не вошла в тест-контур: {card}"
    );
    assert!(card.contains("depth: lite"), "глубина строки цела: {card}");
    let log = std::fs::read_to_string(&server_log).unwrap_or_default();
    let tester_spawn = log.lines().any(|l| {
        l.contains("\"event\":\"spawn.done\"")
            && l.contains("\"number\":910")
            && l.contains("\"slot\":\"Test\"")
    });
    assert!(
        !tester_spawn,
        "тестер по укороченной строке не спавнится\n{}",
        log_tail(&server_log)
    );

    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

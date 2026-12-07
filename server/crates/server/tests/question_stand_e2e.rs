//! E2E вопросов агентов (#2007, гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) доставляет вопрос роли
//! задачи и возвращает ответ спрашивающему — без владельца.
//!
//! Сценарий:
//!   1. строка 903 в Testing; мок-тестер держит раунд (`MOCK_VERDICTS=test:hold`)
//!      — статус не двигается, сессия жива и idle;
//!   2. внешняя сессия-спрашивающий создана на моке (union-скан её видит);
//!   3. `task_ask` от неё к роли `tester`: вопрос публикуется комментом,
//!      квитанция называет живого адресата;
//!   4. проход тика доставляет вопрос в сессию тестера, мок отвечает
//!      `task_answer`; обратная нога возвращает ответ спрашивающему;
//!   5. держатель стадии на Q&A-комменты не будится (адресованные комменты
//!      выведены из хвоста будильника).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test question_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions, BEARER};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_QUESTION: &str = "question.delivered";
const EV_ANSWER: &str = "question.answer_delivered";
const EV_WAKE: &str = "wakeup.delivered";
const ROW: u64 = 903;

/// Последнее событие JSON-лога сервера с данным event.
fn last_event(log: &Path, event: &str) -> Option<Value> {
    std::fs::read_to_string(log)
        .ok()?
        .lines()
        .rev()
        .find_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            (v["fields"]["event"] == event).then_some(v)
        })
}

fn has_wakeup_for_row(log: &Path) -> bool {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|v| v["fields"]["event"] == EV_WAKE && v["fields"]["number"] == ROW)
}

/// Внешняя сессия-спрашивающий: создаётся на моке, union-скан её видит.
async fn create_asker(http: &reqwest::Client, mock_port: u16, dir: &Path) -> String {
    let resp = http
        .post(format!("http://127.0.0.1:{mock_port}/api/session"))
        .json(&json!({
            "agent": "developer",
            "title": "asker",
            "location": { "directory": dir.join("checkout").display().to_string() },
            "model": { "providerID": "opencode-go", "id": "hy4-flash-free" }
        }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("create asker session");
    let body: Value = resp.json().await.expect("create asker JSON");
    let id = body["data"]["id"].as_str().expect("asker id").to_string();
    // Ход спрашивающего: idle-проба обратной ноги требует завершённого хода.
    http.post(format!(
        "http://127.0.0.1:{mock_port}/api/session/{id}/prompt"
    ))
    .json(&json!({ "text": "wake up (stand asker)" }))
    .timeout(Duration::from_secs(5))
    .send()
    .await
    .expect("asker prompt");
    id
}

#[tokio::test]
async fn question_loop_delivers_without_the_owner() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    // Тестер держит раунд: строка остаётся в Testing с живой idle-сессией.
    std::env::set_var("MOCK_VERDICTS", "test:hold");
    // Мок работает агентом (иначе plain-режим ход не разыгрывает).
    std::env::set_var("MOCK_MODE", "agent");
    // Мок ходит в сервер стенда: ответ роли публикуется через task_answer.
    std::env::set_var("MOCK_MCP_URL", "http://127.0.0.1:{port}");
    std::env::set_var("MOCK_MCP_TOKEN", BEARER);
    std::env::set_var("MOCK_MCP_PROJECT", "stand");
    let dir = std::env::temp_dir().join(format!("question-stand-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stand = spawn_stand(
        &dir,
        StandOptions {
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "stand:903:Testing")],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Тестер строки 903 поднят.
    let deadline = Instant::now() + Duration::from_secs(60);
    let tester = loop {
        if let Some(event) = last_event(&server_log, EV_SPAWN) {
            if event["fields"]["number"] == ROW {
                if let Some(id) = event["fields"]["session"].as_str() {
                    break id.to_string();
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "спавн тестера строки {ROW} не дожил\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    // 2. Спрашивающий: внешняя живая сессия.
    let asker = create_asker(&http, stand.mock_port, &stand.dir).await;

    // 3. Вопрос роли этой задачи.
    let receipt = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_ask",
        json!({
            "number": ROW,
            "project": "stand",
            "role": "tester",
            "text": "Какие тестовые коммиты покрывают дельту?",
            "session": asker,
        }),
    )
    .await;
    assert!(receipt.contains("q-1"), "квитанция называет qid: {receipt}");
    assert!(
        receipt.contains(&format!("target {tester} (live)")),
        "квитанция называет живого адресата: {receipt}"
    );
    assert!(receipt.contains("rounds left 2"), "{receipt}");

    // 4. Вопрос доставлен роли, ответ вернулся спрашивающему.
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let delivered = last_event(&server_log, EV_QUESTION).is_some();
        let answered = last_event(&server_log, EV_ANSWER).is_some();
        if delivered && answered {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "петля вопроса не замкнулась (delivered={delivered}, answered={answered})\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let delivered = last_event(&server_log, EV_QUESTION).expect("event доставки вопроса");
    assert_eq!(delivered["fields"]["qid"], "q-1");
    assert_eq!(delivered["fields"]["session"], tester.as_str());
    let answered = last_event(&server_log, EV_ANSWER).expect("event возврата ответа");
    assert_eq!(answered["fields"]["qid"], "q-1");
    assert_eq!(answered["fields"]["session"], asker.as_str());

    // 5. Карточка: вопрос и ответ в ленте, ответ цитирует вопрос.
    let card = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_get",
        json!({ "number": ROW, "project": "stand" }),
    )
    .await;
    assert!(card.contains("Вопрос q-1 к роли tester"), "вопрос в ленте");
    assert!(card.contains("Answer to q-1"), "ответ в ленте");
    assert!(
        card.contains("> **Вопрос q-1 к роли tester**"),
        "ответ цитирует вопрос"
    );

    // 6. Держатель стадии на Q&A-комменты не будился.
    assert!(
        !has_wakeup_for_row(&server_log),
        "адресованные комменты разбудили держателя\n{}",
        log_tail(&server_log)
    );
}

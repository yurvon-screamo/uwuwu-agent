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
/// Живая строка в Testing: роль tester держит стадию.
const ROW: u64 = 903;
/// Закрытая строка в Done: окно жизни сессии роли (UC-2, слово владельца
/// 07.12.2026 «Вариант А»). Сессия автора кладётся клеймом, спавна нет.
const ROW_CLOSED: u64 = 904;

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

/// Последнее событие с данным event и номером строки: две строки стенда
/// задают по вопросу, «последнее событие имени» их не различает.
fn last_event_for(log: &Path, event: &str, number: u64) -> Option<Value> {
    std::fs::read_to_string(log)
        .ok()?
        .lines()
        .rev()
        .find_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            (v["fields"]["event"] == event && v["fields"]["number"] == number).then_some(v)
        })
}

fn has_wakeup_for_row(log: &Path, row: u64) -> bool {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|v| v["fields"]["event"] == EV_WAKE && v["fields"]["number"] == row)
}

/// Внешняя сессия на моке, видимая union-скану: создаётся и получает
/// завершённый ход (idle-проба доставки требует finished-ответа).
async fn create_session(http: &reqwest::Client, mock_port: u16, dir: &Path, title: &str) -> String {
    let resp = http
        .post(format!("http://127.0.0.1:{mock_port}/api/session"))
        .json(&json!({
            "agent": "developer",
            "title": title,
            "location": { "directory": dir.join("checkout").display().to_string() },
            "model": { "providerID": "opencode-go", "id": "hy4-flash-free" }
        }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("create session");
    let body: Value = resp.json().await.expect("create session JSON");
    let id = body["data"]["id"].as_str().expect("session id").to_string();
    http.post(format!(
        "http://127.0.0.1:{mock_port}/api/session/{id}/prompt"
    ))
    .json(&json!({ "text": format!("wake up (stand {title})") }))
    .timeout(Duration::from_secs(5))
    .send()
    .await
    .expect("session prompt");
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
            server_env: &[("UWUWU_MOCK_SEED", "stand:903:Testing;stand:904:Done")],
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
    let asker = create_session(&http, stand.mock_port, &stand.dir, "asker").await;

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
        !has_wakeup_for_row(&server_log, ROW),
        "адресованные комменты разбудили держателя\n{}",
        log_tail(&server_log)
    );

    // 7. Закрытая строка (UC-2, слово владельца 07.12.2026 «Вариант А»):
    // Done не отменяет вопрос, пока жива сессия роли. Спавна на терминальной
    // строке нет — сессию автора кладём клеймом в дев-ячейку.
    let author = create_session(&http, stand.mock_port, &stand.dir, "closed-row author").await;
    let claim = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_claim",
        json!({ "number": ROW_CLOSED, "project": "stand", "session": author }),
    )
    .await;
    assert!(
        claim.contains(&format!("dev slot claimed by {author}")),
        "клейм автора на закрытой строке: {claim}"
    );
    let receipt = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_ask",
        json!({
            "number": ROW_CLOSED,
            "project": "stand",
            "role": "author",
            "text": "Что с грамматикой и счётными суффиксами в отчёте?",
            "session": asker,
        }),
    )
    .await;
    assert!(
        receipt.contains(&format!("target {author} (live)")),
        "закрытая строка: квитанция называет живого автора: {receipt}"
    );
    assert!(receipt.contains("q-1"), "{receipt}");
    assert!(receipt.contains("rounds left 2"), "{receipt}");

    // 8. Петля на закрытой строке замкнута: доставка и возврат ответа.
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let delivered = last_event_for(&server_log, EV_QUESTION, ROW_CLOSED).is_some();
        let answered = last_event_for(&server_log, EV_ANSWER, ROW_CLOSED).is_some();
        if delivered && answered {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "петля на закрытой строке не замкнулась (delivered={delivered}, answered={answered})\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let delivered =
        last_event_for(&server_log, EV_QUESTION, ROW_CLOSED).expect("доставка на закрытой строке");
    assert_eq!(delivered["fields"]["session"], author.as_str());
    assert_eq!(
        delivered["fields"]["target_was_holder"], false,
        "закрытая строка не держит стадию — цель не держатель"
    );
    let answered = last_event_for(&server_log, EV_ANSWER, ROW_CLOSED)
        .expect("возврат ответа на закрытой строке");
    assert_eq!(answered["fields"]["session"], asker.as_str());
    assert_eq!(answered["fields"]["closed"], true);

    // 9. Карточка закрытой строки несёт тот же носитель и цитату.
    let card = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_get",
        json!({ "number": ROW_CLOSED, "project": "stand" }),
    )
    .await;
    assert!(card.contains("Вопрос q-1 к роли author"), "вопрос в ленте");
    assert!(
        card.contains("> **Вопрос q-1 к роли author**"),
        "ответ цитирует вопрос"
    );

    // 10. На закрытой строке держателей нет — будить некого.
    assert!(
        !has_wakeup_for_row(&server_log, ROW_CLOSED),
        "Q&A на закрытой строке разбудил держателя\n{}",
        log_tail(&server_log)
    );
}

//! E2E вопросов агентов (#2007, гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) доставляет вопрос роли
//! задачи и возвращает ответ спрашивающему — без владельца.
//!
//! Сценарии (по стенду на тест):
//!   1. `question_loop_delivers_without_the_owner`: строка 903 в Testing,
//!      мок-тестер держит раунд (`MOCK_VERDICTS=test:hold`); внешняя сессия
//!      спрашивает роль `tester`, проход тика доставляет вопрос, мок отвечает
//!      `task_answer`, ответ возвращается спрашивающему; держатель стадии на
//!      Q&A-комменты не будится (адресованные выведены из хвоста будильника).
//!   2. `closed_row_question_loop_delivers_without_the_owner` (UC-2, слово
//!      владельца 07.12.2026 «Вариант А»): строка 904 в Done, сессия автора
//!      жива — вопрос роли `author` принимается и доставляется, ответ
//!      возвращается; спавна на терминальной строке нет, статус не едет.
//!   3. `disabled_mechanism_refuses_ask_and_closes_by_fresh_read`: выключатель
//!      `[pipeline] questions_enabled = false` — `task_ask` отказывает,
//!      `task_answer by="fresh-read"` закрывает вопрос, проход тика молчит.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test question_stand_e2e

mod common;

use common::stand::{
    e2e_enabled, log_tail, mcp_call, spawn_stand, spawn_stand_tweaked, stand_dir, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_QUESTION: &str = "question.delivered";
const EV_ANSWER: &str = "question.answer_delivered";
const EV_WAKE: &str = "wakeup.delivered";
/// Живая строка в Testing: роль tester держит стадию.
const ROW: u64 = 903;
/// Закрытая строка в Done: окно жизни сессии роли (UC-2).
const ROW_CLOSED: u64 = 904;

/// Предсостояние стенда с выключенным механизмом. Две записи:
/// * `q-1` — вопрос «нет сессии» (исход уже стоит, закрывает его только
///   спрашивающий свежим прочтением);
/// * `q-2` — открытый `Queued` с мёртвой целью: проходу есть работа даже
///   при выключенном механизме (проба цели, исход, обратная нога), поэтому
///   его молчание — падающая проверка, а не «нечего доставлять».
///
/// Момент вопроса — «сейчас», иначе гигиена снимает закрытую запись
/// старше TTL + суток.
fn disabled_state() -> String {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("test clock")
        .as_millis() as u64;
    format!(
        r#"{{
  "questions": {{
    "Задачи stand:903": [{{
      "qid": "q-1",
      "role": "author",
      "comment_id": "c_pre_state",
      "asked_ms": {now_ms},
      "round_status": "Testing",
      "asker_session": "ses_preall_asker",
      "asker_executor": "mock",
      "complexity": "regular",
      "priority": "medium",
      "state": {{"state": "unanswered", "reason": {{"reason": "no_session"}}, "at": {now_ms}}},
      "answer_notified": true
    }}, {{
      "qid": "q-2",
      "role": "author",
      "comment_id": "c_pre_queued",
      "asked_ms": {now_ms},
      "round_status": "Testing",
      "asker_session": "ses_preall_asker",
      "asker_executor": "mock",
      "complexity": "regular",
      "priority": "medium",
      "state": {{"state": "queued", "target": "ses_gone"}},
      "answer_notified": false
    }}]
  }},
  "question_seq": {{"Задачи stand:903": 2}}
}}"#
    )
}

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

/// Последнее событие с данным event и номером строки.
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

fn has_event_for(log: &Path, event: &str, number: u64) -> bool {
    last_event_for(log, event, number).is_some()
}

fn has_event(log: &Path, event: &str) -> bool {
    last_event(log, event).is_some()
}

/// Число тиков в журнале: ожидание «тик после вызова» без гонки со стартом.
fn tick_count(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["fields"]["event"] == "tick.completed")
        .count()
}

/// Внешняя сессия на моке, видимая union-скану: создаётся и получает
/// завершённый ход (idle-проба доставки требует finished-ответа).
async fn create_session(http: &reqwest::Client, mock_port: u16, dir: &Path, title: &str) -> String {
    // Мок стартует после сервера стенда; первый POST может обогнать
    // его bind — ждём готовности порта вместо гонки (#2434).
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let ready = http
            .get(format!("http://127.0.0.1:{mock_port}/api/session?limit=1"))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        if ready.is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "мок не поднялся за 15с на порту {mock_port}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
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

/// Env мока живой петли для `StandOptions::mock_env`: мок работает агентом
/// (иначе plain-режим ход не разыгрывает) и ходит в сервер стенда, чтобы
/// ответ роли публиковался через `task_answer`. Порт стенда — маркер `{port}`.
const LIVE_MOCK_ENV: &[(&str, &str)] = &[
    ("MOCK_MODE", "agent"),
    ("MOCK_MCP_URL", "http://127.0.0.1:{port}"),
    ("MOCK_MCP_PROJECT", "stand"),
];

/// То же плюс сценарный вердикт: тестер держит раунд, статус не двигается.
const LIVE_MOCK_ENV_HOLD: &[(&str, &str)] = &[
    ("MOCK_MODE", "agent"),
    ("MOCK_MCP_URL", "http://127.0.0.1:{port}"),
    ("MOCK_MCP_PROJECT", "stand"),
    ("MOCK_VERDICTS", "test:hold"),
];

#[tokio::test]
async fn question_loop_delivers_without_the_owner() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    // Тестер держит раунд: строка остаётся в Testing с живой idle-сессией.
    let dir = stand_dir("question-stand-e2e-live");
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: LIVE_MOCK_ENV_HOLD,
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:903:Testing")],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Тестер строки 903 поднят.
    let deadline = Instant::now() + Duration::from_secs(60);
    let tester = loop {
        if let Some(event) = last_event_for(&server_log, EV_SPAWN, ROW) {
            if let Some(id) = event["fields"]["session"].as_str() {
                break id.to_string();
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
        &stand.token,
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
        let delivered = last_event_for(&server_log, EV_QUESTION, ROW).is_some();
        let answered = last_event_for(&server_log, EV_ANSWER, ROW).is_some();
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
    let delivered = last_event_for(&server_log, EV_QUESTION, ROW).expect("event доставки вопроса");
    assert_eq!(delivered["fields"]["qid"], "q-1");
    assert_eq!(delivered["fields"]["session"], tester.as_str());
    assert_eq!(delivered["fields"]["target_was_holder"], true);
    let answered = last_event_for(&server_log, EV_ANSWER, ROW).expect("event возврата ответа");
    assert_eq!(answered["fields"]["qid"], "q-1");
    assert_eq!(answered["fields"]["session"], asker.as_str());

    // 5. Карточка: вопрос и ответ в ленте, ответ цитирует вопрос.
    let card = mcp_call(
        &http,
        stand.port,
        &stand.token,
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

    // 6. Держатель стадии на Q&A-комменты не будился. Строка держит
    // стадию — журнал wakeup у неё существует и может сработать.
    assert!(
        !has_event_for(&server_log, EV_WAKE, ROW),
        "адресованные комменты разбудили держателя\n{}",
        log_tail(&server_log)
    );
    drop(stand);
}

#[tokio::test]
async fn closed_row_question_loop_delivers_without_the_owner() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    // Терминальная строка: спавна не будет. Зависимость фикстуры —
    // `task_claim` пишет ячейку без проверки статуса (`tasks/write.rs`);
    // гард «клейм только для In Progress» потребует другого способа
    // положить сессию роли в закрытую строку.
    let dir = stand_dir("question-stand-e2e-closed");
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: LIVE_MOCK_ENV,
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:904:Done")],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Сессия роли `author` на закрытой строке — клеймом в дев-ячейку.
    let author = create_session(&http, stand.mock_port, &stand.dir, "closed-row author").await;
    let claim = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_claim",
        json!({ "number": ROW_CLOSED, "project": "stand", "session": author }),
    )
    .await;
    assert!(
        claim.contains(&format!("dev slot claimed by {author}")),
        "клейм автора на закрытой строке: {claim}"
    );
    let asker = create_session(&http, stand.mock_port, &stand.dir, "asker").await;

    // 2. Вопрос роли принят: Done не отменяет окно жизни сессии (UC-2).
    let receipt = mcp_call(
        &http,
        stand.port,
        &stand.token,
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

    // 3. Петля замкнута: доставка и возврат ответа.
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

    // 4. Карточка несёт тот же носитель, ответ цитирует вопрос.
    let card = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": ROW_CLOSED, "project": "stand" }),
    )
    .await;
    assert!(card.contains("Вопрос q-1 к роли author"), "вопрос в ленте");
    assert!(
        card.contains("> **Вопрос q-1 к роли author**"),
        "ответ цитирует вопрос"
    );

    // 5. Проверки, которые умеют падать: на терминальной строке спавна нет,
    // статус после петли не уехал — Done. (`wakeup.delivered` здесь не
    // пишется по устройству будильника: у строки без слота стадии журнала
    // нет, ноль события был бы ассертом ни о чём.)
    assert!(
        !has_event_for(&server_log, EV_SPAWN, ROW_CLOSED),
        "закрытая строка спавнила сессию\n{}",
        log_tail(&server_log)
    );
    let header = card.lines().next().unwrap_or_default();
    assert!(
        header.contains("— Done"),
        "статус закрытой строки после петли: {header}"
    );
    drop(stand);
}

#[tokio::test]
async fn disabled_mechanism_refuses_ask_and_closes_by_fresh_read() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("question-stand-e2e-disabled");
    let state = disabled_state();
    let stand = spawn_stand_tweaked(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: Some(&state),
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:903:Testing")],
            capture_sessions: false,
        },
        &|config| {
            // Выключатель задан общей RUNTIME_CFG — стенд подменяет строку.
            assert!(
                config.contains("questions_enabled = true"),
                "стенд: ключ выключателя в конфиге есть"
            );
            *config = config.replace("questions_enabled = true", "questions_enabled = false");
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Механизм выключен: `task_ask` отказывает текстом с ключом.
    let refused = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_ask",
        json!({
            "number": ROW,
            "project": "stand",
            "role": "tester",
            "text": "выключено?",
            "session": "ses_preall_asker",
        }),
    )
    .await;
    assert!(
        refused.contains("questions between agents are disabled"),
        "отказ task_ask при выключенном механизме: {refused}"
    );
    assert!(refused.contains("questions_enabled = false"), "{refused}");

    // 2. `task_answer` работает: заданный вопрос закрывается свежим
    // прочтением, возвратного пробуждения нет.
    let closed = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_answer",
        json!({
            "number": ROW,
            "project": "stand",
            "qid": "q-1",
            "text": "прочитал сам: ответ в отчёте, раздел Доставка",
            "session": "ses_preall_asker",
            "by": "fresh-read",
        }),
    )
    .await;
    assert!(
        closed.contains("fresh read"),
        "квитанция свежего чтения: {closed}"
    );
    assert!(closed.contains("no wakeup"), "{closed}");

    // 3. Карточка: вопрос пришёл из предсостояния, ответ опубликован;
    // нового вопроса при выключенном механизме не появилось.
    let card = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": ROW, "project": "stand" }),
    )
    .await;
    assert!(card.contains("Answer to q-1"), "ответ в карточке: {card}");
    assert!(
        !card.contains("(спрашивающий:"),
        "новый вопрос не публикуется при выключенном механизме"
    );

    // 4. Проход молчит. В предсостоянии есть открытый `q-2` с мёртвой
    // целью — проходу есть работа: пробы цели хватит, чтобы сломать
    // молчание событиями `question.target_gone` и `question.answer_undelivered`
    // (мутация «гейт не читает выключатель» — красная). Ждём тик после
    // вызова: гейт — первая строка прохода.
    let ticks_before = tick_count(&server_log);
    let deadline = Instant::now() + Duration::from_secs(40);
    while tick_count(&server_log) <= ticks_before {
        assert!(
            Instant::now() < deadline,
            "тик не прошёл после вызова\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    for event in [
        "question.target_gone",
        "question.unanswered",
        "question.answer_undelivered",
        EV_QUESTION,
        EV_ANSWER,
    ] {
        assert!(
            !has_event(&server_log, event),
            "выключенный механизм не должен эмитить {event}\n{}",
            log_tail(&server_log)
        );
    }
    drop(stand);
}

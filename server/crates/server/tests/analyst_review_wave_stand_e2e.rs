//! E2E главного сценария #1634 (гейт UWUWU_E2E=1): живая волна ревью
//! аналитики на memory-стенде (hub driver=memory, executor =
//! mock_opencode в agent-режиме) едет в мастер-сессию проекта, а не во
//! fresh-спавн — то, что тестировщик гонял руками на стенде scratch/stand.
//!
//! Сценарий (главный путь, привязка роль:проект):
//!   1. строка 901 в Review Analys → волна спавнит мастер-сессию,
//!      привязка (сессия/модель/checkout) пишется в state.json,
//!      мок доводит строку до Todo;
//!   2. строка 902 в Review Analys → волна reuse'ит ТУ ЖЕ сессию
//!      (новых спавнов нет), строка тоже доходит до Todo;
//!   3. idle-мастер с нулевыми порогами [compact] → нативный compact
//!      admitted, метка в state.json;
//!   4. удаление мастер-сессии → следующая волна пересоздаёт сессию
//!      и перезаписывает привязку (самовосстановление, без застревания).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test analyst_review_wave_stand_e2e
//! Длительность ~2 мин: волны едут по тикам сервера (poll_sec 10).

mod common;
use common::stand::{
    e2e_enabled, log_tail, mcp_call, spawn_stand_tweaked, stand_dir, Stand, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWNED: &str = "analys_review.spawned";
const EV_REUSED: &str = "analys_review.reused";
const EV_COMPACTED: &str = "analys_review.compacted";
const PROJECT: &str = "stand";
/// Доска стенда: дефолт конфига — «Задачи {project}» (config.rs); сид-тег
/// обязан совпадать с именем доски, иначе строка невидима (#2434).
const BOARD: &str = "Задачи stand";

/// Ожидаемая модель аналитик-ревьюера в сырой форме `provider/id[#variant]`
/// (#2629): выводится из `models_fixture()` — того же источника, что
/// fallback-карта бинаря; литерала в стенде нет, флип фикстуры флипает
/// ожидание. `Display`/`raw` у `SpawnModel` нет — форматтер локальный,
/// прод-API домена ради теста не расширяем.
fn expected_model_raw() -> String {
    let model = uwuwu_usecase::spawn_models::models_fixture()
        .for_agent(uwuwu_domain::Agent::AnalystReviewer);
    match &model.variant {
        Some(variant) => format!("{}/{}#{variant}", model.model.provider(), model.model.id()),
        None => format!("{}/{}", model.model.provider(), model.model.id()),
    }
}

/// Env мока волны (режим agent): общий харнес ставит plain/500 и
/// MOCK_MCP_TOKEN выданным токеном сам — тест токен не трогает (#2273).
const MOCK_ENV: &[(&str, &str)] = &[
    ("MOCK_MODE", "agent"),
    ("MOCK_STEP_MS", "300"),
    ("MOCK_MCP_URL", "http://127.0.0.1:{port}"),
    ("MOCK_MCP_PROJECT", PROJECT),
];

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

fn count_event(log: &Path, needle: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(needle))
        .count()
}

async fn wait_event(log: &Path, event: &str, secs: u64, what: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = last_event(log, event) {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "{what} не наступило за {secs}с\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn wait_status(
    http: &reqwest::Client,
    stand: &Stand,
    number: u64,
    want: &str,
    secs: u64,
) -> String {
    let (port, token) = (stand.port, stand.token.as_str());
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let row = mcp_call(
            http,
            port,
            token,
            "task_get",
            json!({ "number": number, "project": PROJECT }),
        )
        .await;
        if row.contains(want) {
            return row;
        }
        assert!(
            Instant::now() < deadline,
            "строка {number} не дошла до «{want}» за {secs}с: {row}"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn binding_of(dir: &Path) -> Value {
    let raw = std::fs::read_to_string(dir.join("state.json")).expect("state.json читается");
    let state: Value = serde_json::from_str(&raw).expect("state.json валиден");
    state["master"]["analyst-reviewer:stand"].clone()
}

/// Номер из квитанции «task #N created …» — строки нумерует носитель.
fn created_number(receipt: &str) -> u64 {
    receipt
        .split('#')
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("create не отдал номер: {receipt}"))
}

async fn seed_review_row(http: &reqwest::Client, stand: &Stand, title: &str, probe: &str) -> u64 {
    let (port, token) = (stand.port, stand.token.as_str());
    let receipt = mcp_call(
        http,
        port,
        token,
        "task_create",
        json!({ "project": PROJECT, "title": title,
                "body": format!("## Постановка\n\n{probe}\n"),
                "priority": "medium", "automerge": true }),
    )
    .await;
    let number = created_number(&receipt);
    mcp_call(
        http,
        port,
        token,
        "task_edit",
        json!({ "number": number, "project": PROJECT, "status": "Review Analys" }),
    )
    .await;
    number
}

#[tokio::test]
async fn review_wave_rides_master_session_then_respawns_after_loss() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("analys-review-stand");
    let seed = format!("{BOARD}:901:Review Analys");
    // Отличия локального харнеса от общего — точечной правкой конфига:
    // cup волны и секция [compact] (срез 2, #2273). Секцию [oauth] и
    // MOCK_MCP_TOKEN общий спавн ставит сам.
    let stand = spawn_stand_tweaked(
        &dir,
        StandOptions {
            config_extra: "",
            server_env: &[("UWUWU_MOCK_SEED", seed.as_str())],
            pre_state: None,
            capture_sessions: false,
            mock_env: MOCK_ENV,
        },
        &|config: &mut String| {
            assert!(
                config.contains("cup = 2"),
                "шаблон общего харнеса без cup = 2 — замыкание analyst промахнётся молча"
            );
            assert!(
                config.contains("[[project]]"),
                "шаблон общего харнеса без [[project]] — секция [compact] встанет не туда"
            );
            *config = config.replace("cup = 2", "cup = 7");
            *config = config.replace(
                "[[project]]",
                "[compact]\nidle_min = 0\nmin_context_pct = 0.0\ncooldown_min = 1\n\n[[project]]",
            );
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Первая волна: привязки нет — спавн мастер-сессии, мок доводит
    // строку до Todo, привязка пишется в state.json.
    let spawned = wait_event(&server_log, EV_SPAWNED, 60, "первый спавн волны").await;
    let master = spawned["fields"]["session"]
        .as_str()
        .expect("session id")
        .to_string();
    wait_status(&http, &stand, 901, "Todo", 60).await;
    let bound = binding_of(&stand.dir);
    assert_eq!(
        bound["session"].as_str(),
        Some(master.as_str()),
        "привязка указывает на спавн-сессию"
    );
    let expected_model = expected_model_raw();
    assert_eq!(
        bound["model"].as_str(),
        Some(expected_model.as_str()),
        "модель рождения — карта сервера (срез 4)"
    );
    assert!(
        bound["checkout"].as_str().is_some_and(|c| !c.is_empty()),
        "checkout привязки записан"
    );

    // 2. Вторая волна: та же сессия reuse'ится, новых спавнов нет.
    let second = seed_review_row(&http, &stand, "вторая волна", "probe-reuse").await;
    let reused = wait_event(&server_log, EV_REUSED, 60, "reuse второй волны").await;
    assert_eq!(
        reused["fields"]["session"].as_str(),
        Some(master.as_str()),
        "вторая волна едет в ту же сессию"
    );
    assert_eq!(
        count_event(&server_log, EV_SPAWNED),
        1,
        "новых спавнов нет — reuse, не пересоздание"
    );
    wait_status(&http, &stand, second, "Todo", 60).await;

    // 3. Idle-компакт: нулевые пороги admit'ят нативный compact мастера.
    wait_event(&server_log, EV_COMPACTED, 90, "компакт мастера").await;
    assert!(
        binding_of(&stand.dir)["compact_ms"].as_u64().unwrap_or(0) > 0,
        "метка компакта персистентна"
    );

    // 4. Потеря сессии: удаление на исполнителе → следующая волна
    // пересоздаёт сессию и перезаписывает привязку (без застревания).
    let del: reqwest::Response = http
        .delete(format!(
            "http://127.0.0.1:{}/api/session/{master}",
            stand.mock_port
        ))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("DELETE session");
    assert!(del.status().is_success(), "мок удалил сессию");
    let third = seed_review_row(&http, &stand, "третья волна", "probe-respawn").await;
    let deadline = Instant::now() + Duration::from_secs(60);
    let respawned = loop {
        if count_event(&server_log, EV_SPAWNED) >= 2 {
            break last_event(&server_log, EV_SPAWNED).expect("второй спавн");
        }
        assert!(
            Instant::now() < deadline,
            "пересоздание после потери не наступило\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    let fresh = respawned["fields"]["session"].as_str().expect("session id");
    assert_ne!(fresh, master, "сессия пересоздана, не воскрешена");
    assert_eq!(
        binding_of(&stand.dir)["session"].as_str(),
        Some(fresh),
        "привязка перезаписана новой сессией"
    );
    wait_status(&http, &stand, third, "Todo", 60).await;

    drop(stand);
}

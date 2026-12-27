//! E2E главного сценария #1684 (гейт `UWUWU_E2E=1`): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) кладёт разрешённую
//! модель в тело каждого спавна.
//!
//! #2475: карты моделей уехали в `spawn_settings` реестра (PG-режим);
//! memory-режим стендов питается зашитой фикстурой сервера — ожидания
//! ниже это те самые значения: flash-агенты (developer/tester) несут
//! flash, bootstrap — common, ревьюеры — smart. Волна аналитика снесена
//! (#3250): спавна analyst на стенде нет, его алиас покрыт юнит-пинами.
//!
//! Тела POST /api/session ловит тестовый прокси из общего харнеса
//! (`capture.jsonl`): сам mock_opencode модель в лог не пишет.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test model_alias_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, spawn_stand, stand_dir, StandOptions};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

const SEEDS: &str = "901:Testing;902:Design;903:Analys;904:Result review;905:Plan review";
// 903 в Analys — строка-сирота после сноса волны (#3250): висит, не спавнится.
/// Raw-модели стендовой фикстуры memory-источника (#2475).
const FLASH: &str = "test/flash-model/high";
const COMMON: &str = "test/common-model/high";
const SMART: &str = "test/smart-model/max";

fn model_of(body: &Value) -> String {
    let model = &body["model"];
    format!(
        "{}/{}/{}",
        model["providerID"].as_str().unwrap_or_default(),
        model["id"].as_str().unwrap_or_default(),
        model["variant"].as_str().unwrap_or_default()
    )
}

/// Агент → модель из перехваченных тел живых спавнов. У bootstrap-сессии
/// поля `agent` нет — она числится как `default`.
fn captured_models(dir: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(dir.join("capture.jsonl")).unwrap_or_default();
    let mut seen = HashMap::new();
    for line in text.lines() {
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if rec["method"].as_str() != Some("POST")
            || !rec["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with("/api/session")
        {
            continue;
        }
        let agent = rec["body"]["agent"]
            .as_str()
            .unwrap_or("default")
            .to_string();
        seen.insert(agent, model_of(&rec["body"]));
    }
    seen
}

async fn wait_models(dir: &Path, agents: &[&str]) -> HashMap<String, String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let seen = captured_models(dir);
        if agents.iter().all(|a| seen.contains_key(*a)) {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "спавны не дошли до всех агентов: {:?}\ncapture: {:?}\nserver: {}",
            agents,
            seen,
            log_tail(&dir.join("server.log"))
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test]
async fn alias_layers_reach_live_spawns_from_memory_fixture() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let want_agents = [
        "default",
        "developer",
        "tester",
        "plan-reviewer",
        "code-quality-reviewer",
    ];
    let dir = stand_dir("alias-e2e-memory");

    // Раскладка стендовой фикстуры доезжает до спавнов: bootstrap —
    // common, developer и tester — flash, ревьюеры — smart.
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", SEEDS)],
            capture_sessions: true,
        },
    )
    .await;
    let seen = wait_models(&dir, &want_agents).await;
    assert_eq!(
        seen.get("default").map(String::as_str),
        Some(COMMON),
        "bootstrap — common"
    );
    assert_eq!(
        seen.get("developer").map(String::as_str),
        Some(FLASH),
        "developer — flash"
    );
    assert_eq!(
        seen.get("tester").map(String::as_str),
        Some(FLASH),
        "tester — flash"
    );
    assert_eq!(
        seen.get("plan-reviewer").map(String::as_str),
        Some(SMART),
        "plan-reviewer — smart"
    );
    assert_eq!(
        seen.get("code-quality-reviewer").map(String::as_str),
        Some(SMART),
        "code-quality-reviewer — smart"
    );
    drop(stand);
}

//! E2E среза D (#1933): смена `Complexity` строки доезжает до модели
//! живой сессии. Правка едет через MCP (`task_edit`), тик пересчитывает
//! модель слота по новой сложности (сдвиг алиаса flash → common) и шлёт
//! `POST /session/:id/model`; событие `wakeup.model_actualized` несёт
//! номер строки.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test complexity_model_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions, BEARER};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_ACTUALIZED: &str = "wakeup.model_actualized";
const FLASH: &str = "hy4-flash-free";
const COMMON: &str = "deepseek-v4.1-flash";

/// Карта стенда с различимыми flash и common: иначе сдвиг сложности
/// не виден и пин ничего не проверяет.
const MODELS: &str = r#"
[executor.model_aliases]
flash = "opencode-go/hy4-flash-free"
common = "opencode-go/deepseek-v4.1-flash"
smart = "zai-coding-plan/glm-5.4"
[executor.models]
default = "flash"
developer = "flash"
plan-reviewer = "smart"
code-quality-reviewer = "smart"
tester = "flash"
test-reviewer = "smart"
analyst = "flash"
analyst-reviewer = "smart"
dreamer = "common"
"#;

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

async fn session_model(http: &reqwest::Client, mock_port: u16, session: &str) -> Value {
    let resp = http
        .get(format!(
            "http://127.0.0.1:{mock_port}/api/session/{session}"
        ))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("GET session");
    resp.json::<Value>().await.expect("GET session JSON")["model"].clone()
}

#[tokio::test]
async fn complexity_edit_switches_the_live_session_model() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("complexity-model-stand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: MODELS,
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "stand:903:In Progress")],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Строка в In Progress: дев-сессия спавнится на flash.
    let deadline = Instant::now() + Duration::from_secs(60);
    let session = loop {
        if let Some(event) = last_event(&server_log, EV_SPAWN) {
            if let Some(id) = event["fields"]["session"].as_str() {
                break id.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "спавн строки 903 не дожил\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let initial = session_model(&http, stand.mock_port, &session).await;
    assert_eq!(initial["id"], FLASH, "старт на flash: {initial}");

    // 2. Владелец меняет сложность: тик пересчитывает модель слота.
    let receipt = mcp_call(
        &http,
        stand.port,
        BEARER,
        "task_edit",
        json!({"number": 903, "project": "stand", "complexity": "high"}),
    )
    .await;
    assert!(
        receipt.contains("complexity") || receipt.contains("updated"),
        "правка сложности не принята: {receipt}"
    );

    // 3. Модель живой сессии — сдвинутый алиас (common), событие на строку.
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let model = session_model(&http, stand.mock_port, &session).await;
        if model["id"] == COMMON {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "модель сессии не пересчитана: {model}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let actualized = last_event(&server_log, EV_ACTUALIZED).expect("event актуализации модели");
    assert_eq!(
        actualized["fields"]["number"], 903,
        "событие адресовано строке"
    );
    assert_eq!(
        actualized["fields"]["model"],
        format!("opencode-go/{COMMON}"),
        "event несёт сдвинутую модель: {actualized}"
    );

    // Тест убирает свой стенд (прецедент wakeup_model_stand_e2e): иначе
    // каждый прогон оставляет конфиг, state.json и логи в /tmp.
    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

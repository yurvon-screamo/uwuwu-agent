//! E2E главного сценария #1684 (гейт `UWUWU_E2E=1`): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) получает алиасы из конфига
//! и кладёт разрешённую модель в тело каждого спавна.
//!
//! Сценарий, воспроизведённый тестировщиком на изолированном стенде:
//!   1. разная raw у трёх алиасов → flash-агенты и bootstrap несут flash,
//!      tester — common, plan-reviewer — smart; code-quality-reviewer
//!      намеренно переназначен на flash — это проверка слоя назначений;
//!   2. правка raw только у алиаса flash → flash-группа и переназначенный
//!      ревьювер едут на новой модели; tester и plan-reviewer не задеты.
//!
//! Тела POST /api/session ловит тестовый прокси из общего харнеса
//! (`capture.jsonl`): сам mock_opencode модель в лог не пишет.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test model_alias_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, spawn_stand, StandOptions};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Каталог стенда убирается и при красном прогоне (мутации/паника) —
/// хвост в системном temp не остаётся.
struct AliasTempDirGuard(PathBuf);

impl AliasTempDirGuard {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("alias-e2e-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for AliasTempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ALIASES_V2: &str = "[executor.model_aliases]\n\
    flash = \"p/flash-v2#high\"\n\
    common = \"p/common-v2#high\"\n\
    smart = \"p/smart-v2#high\"\n\n";

const ALIASES_V3: &str = "[executor.model_aliases]\n\
    flash = \"p/flash-v3#high\"\n\
    common = \"p/common-v2#high\"\n\
    smart = \"p/smart-v2#high\"\n\n";

const ASSIGNMENTS: &str = "[executor.models]\n\
    default = \"flash\"\n\
    developer = \"flash\"\n\
    analyst = \"flash\"\n\
    tester = \"common\"\n\
    plan-reviewer = \"smart\"\n\
    code-quality-reviewer = \"flash\"\n\
    test-reviewer = \"smart\"\n\
    analyst-reviewer = \"smart\"\n\
    dreamer = \"common\"\n\n";

const SEEDS: &str = "901:Testing;902:Design;903:Analys;904:Result review;905:Plan review";
const FLASH_V2: &str = "p/flash-v2/high";
const FLASH_V3: &str = "p/flash-v3/high";
const COMMON_V2: &str = "p/common-v2/high";
const SMART_V2: &str = "p/smart-v2/high";

fn model_of(body: &Value) -> String {
    let model = &body["model"];
    format!(
        "{}/{}/{}",
        model["providerID"].as_str().unwrap_or_default(),
        model["id"].as_str().unwrap_or_default(),
        model["variant"].as_str().unwrap_or_default()
    )
}

/// Все модели из перехваченных живых POST /api/session (агенты и боты).
fn captured_session_models(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("capture.jsonl")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let rec: Value = serde_json::from_str(line).ok()?;
            if rec["method"].as_str() != Some("POST")
                || !rec["path"]
                    .as_str()
                    .unwrap_or_default()
                    .ends_with("/api/session")
            {
                return None;
            }
            Some(model_of(&rec["body"]))
        })
        .collect()
}

/// Минимальный ТГ-стенд: один апдейт по каждому токену бота, чтобы раннер
/// дошёл до создания сессии (иначе сессия бота ленивая и модели не видно).
async fn tg_stub() -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("tg stub bind");
    let port = listener.local_addr().expect("tg stub addr").port();
    tokio::spawn(async move {
        let mut seen = HashSet::new();
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                continue;
            };
            let mut buf = [0u8; 2048];
            let n = client.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let path = head.split_whitespace().nth(1).unwrap_or_default();
            let body = if path.contains("/getUpdates") {
                let token = path
                    .split("/bot")
                    .nth(1)
                    .unwrap_or_default()
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                if seen.insert(token) {
                    json!({"ok": true, "result": [{"update_id": 1, "message": {
                        "message_id": 1, "chat": {"type": "private", "id": 42},
                        "from": {"username": "operator"}, "text": "привет"}}]})
                } else {
                    json!({"ok": true, "result": []})
                }
            } else {
                json!({"ok": true, "result": {}})
            };
            let bytes = body.to_string();
            let out = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{}",
                bytes.len(),
                bytes
            );
            let _ = client.write_all(out.as_bytes()).await;
        }
    });
    port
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
async fn alias_layers_reach_live_spawns_and_one_edit_moves_whole_group() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let want_agents = [
        "default",
        "developer",
        "analyst",
        "tester",
        "plan-reviewer",
        "code-quality-reviewer",
    ];
    let config_v2 = format!("{ALIASES_V2}{ASSIGNMENTS}");
    let config_v3 = format!("{ALIASES_V3}{ASSIGNMENTS}");
    let dir_v2 = AliasTempDirGuard::new("v2");
    let dir_v3 = AliasTempDirGuard::new("v3");

    // 1. Раскладка алиасов и неканоническое назначение доезжают до спавнов.
    let stand_v2 = spawn_stand(
        &dir_v2.0,
        StandOptions {
            mock_env: &[],
            config_extra: &config_v2,
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", SEEDS)],
            capture_sessions: true,
        },
    )
    .await;
    let v2 = wait_models(&dir_v2.0, &want_agents).await;
    for agent in ["default", "developer", "analyst"] {
        assert_eq!(
            v2.get(agent).map(String::as_str),
            Some(FLASH_V2),
            "{agent}: flash-группа не получила raw алиаса flash"
        );
    }
    assert_eq!(
        v2.get("tester").map(String::as_str),
        Some(COMMON_V2),
        "tester — common"
    );
    assert_eq!(
        v2.get("plan-reviewer").map(String::as_str),
        Some(SMART_V2),
        "plan-reviewer — smart: алиас не тронут"
    );
    // Назначение неканоническое: код-ревьювер переназначен на flash.
    // Именно этот слой доезжает до живого спавна и проверяется здесь;
    // мутация клея, отдающая назначения как None, краснит этот ассерт.
    assert_eq!(
        v2.get("code-quality-reviewer").map(String::as_str),
        Some(FLASH_V2),
        "назначение code-quality-reviewer → flash не доехало до спавна"
    );
    drop(stand_v2);

    // 2. Одна правка raw у алиаса flash: группа едет на новой модели,
    //    назначения агентов и остальные алиасы не тронуты.
    let stand_v3 = spawn_stand(
        &dir_v3.0,
        StandOptions {
            mock_env: &[],
            config_extra: &config_v3,
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", SEEDS)],
            capture_sessions: true,
        },
    )
    .await;
    let v3 = wait_models(&dir_v3.0, &want_agents).await;
    for agent in ["default", "developer", "analyst"] {
        assert_eq!(
            v3.get(agent).map(String::as_str),
            Some(FLASH_V3),
            "{agent}: правка алиаса flash не доехала до группы"
        );
    }
    assert_eq!(
        v3.get("tester").map(String::as_str),
        Some(COMMON_V2),
        "tester не должен измениться от правки flash"
    );
    assert_eq!(
        v3.get("plan-reviewer").map(String::as_str),
        Some(SMART_V2),
        "ревьювер на smart не должен измениться от правки flash"
    );
    assert_eq!(
        v3.get("code-quality-reviewer").map(String::as_str),
        Some(FLASH_V3),
        "ревьювер, переназначенный на flash, едет вместе с группой"
    );
    drop(stand_v3);
}

/// Главный сценарий #1767 на живом сервере: док бота несёт `model: smart`,
/// карта `[executor.model_aliases]` задаёт raw один раз, сессия бота уходит
/// на raw алиаса — ровно тот запрос, что и в ручном прогоне стенда.
#[tokio::test]
async fn bot_doc_alias_reaches_live_session() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let dir = AliasTempDirGuard::new("bots");
    let tg_port = tg_stub().await;
    let tg_api = format!("http://127.0.0.1:{tg_port}");
    let docs = json!({
        "bot/Помощник/README": format!(
            "---\ntitle: помощник\nmodel: smart\ntoken_env: UWUWU_E2E_BOT_TOKEN_ALIAS\n\
             owner: operator\nworkspace: {}\ngreeting: привет\n---\nтело",
            dir.0.join("checkout").display()
        )
    })
    .to_string();
    let stand = spawn_stand(
        &dir.0,
        StandOptions {
            mock_env: &[],
            config_extra: &format!("{ALIASES_V2}{ASSIGNMENTS}"),
            pre_state: None,
            server_env: &[
                ("UWUWU_MOCK_DOCS", docs.as_str()),
                ("UWUWU_TG_API", tg_api.as_str()),
                ("UWUWU_BOT_DEBOUNCE_MS", "50"),
                ("UWUWU_E2E_BOT_TOKEN_ALIAS", "e2e-bot-token"),
            ],
            capture_sessions: true,
        },
    )
    .await;

    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let models = captured_session_models(&dir.0);
        if models.iter().any(|m| m == SMART_V2) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "сессия бота не получила raw алиаса smart: {:?}\nserver: {}",
            models,
            log_tail(&dir.0.join("server.log"))
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    drop(stand);
}

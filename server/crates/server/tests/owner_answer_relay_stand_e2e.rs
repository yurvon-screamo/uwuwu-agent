//! E2E #2789 (граница (б) #2733): живой сервер + mock_opencode.
//! Релейный `owner_answer` внешнего или фабричного вызывающего не
//! срезается у активного держателя чужой сессии, а своё эхо
//! фабричного вызывающего (= сессия держателя) срезается; после
//! рестарта serve — то же. Активность держателя сдвигается прямым
//! промптом моку СРАЗУ после поста релея (окно тика poll_sec=10) —
//! именно это время делало глобальную метку губительной до фикса.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test owner_answer_relay_stand_e2e

mod common;

use common::stand::{
    e2e_enabled, log_tail, mcp_call, oauth_access_token, oauth_access_token_named, spawn_stand,
    stand_dir, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_WAKE: &str = "wakeup.delivered";
const EXT_TEXT: &str = "владелец: внешний ответ бери работу";
const ECHO_TEXT: &str = "владелец: своё эхо не буди";
const FOREIGN_TEXT: &str = "владелец: фабричный чужой ответ";
const RESTART_TEXT: &str = "владелец: после рестарта бери работу";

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

fn wake_count(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["fields"]["event"] == EV_WAKE && v["fields"]["number"] == 903)
        .count()
}

fn prompt_seen(dir: &Path, text: &str) -> bool {
    std::fs::read_to_string(dir.join("capture.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|r| r["body"]["text"].as_str().is_some_and(|t| t.contains(text)))
}

async fn session_updated(http: &reqwest::Client, mock_port: u16, session: &str) -> u64 {
    let resp = http
        .get(format!(
            "http://127.0.0.1:{mock_port}/api/session/{session}"
        ))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("GET session");
    resp.json::<Value>().await.expect("GET session JSON")["time"]["updated"]
        .as_u64()
        .unwrap_or(0)
}

/// Активность держателя устоялась (plain-ход мока завершён) — как в
/// wakeup_model_stand_e2e: коммент в окно хода срез эха унесёт навсегда.
async fn wait_settled(http: &reqwest::Client, mock_port: u16, session: &str) {
    let mut last = None;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let updated = session_updated(http, mock_port, session).await;
        if last == Some(updated) && updated > 0 {
            return;
        }
        last = Some(updated);
        assert!(Instant::now() < deadline, "активность не устоялась");
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

/// Прямой промпт моку: активность держателя уходит вперёд за пост релея.
async fn bump_activity(http: &reqwest::Client, mock_port: u16, session: &str) {
    let resp = http
        .post(format!(
            "http://127.0.0.1:{mock_port}/api/session/{session}/prompt"
        ))
        .json(&json!({"text": "пинг активности держателя"}))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("прямой промпт моку");
    assert!(
        resp.status().is_success(),
        "мок отказал в промпте: {resp:?}"
    );
}

async fn edit(http: &reqwest::Client, port: u16, token: &str, args: Value) -> String {
    mcp_call(http, port, token, "task_edit", args).await
}

/// Ход строки в Needs attention обычным путём (как фикстура #1619).
async fn park(http: &reqwest::Client, port: u16, token: &str) {
    let receipt = edit(
        http,
        port,
        token,
        json!({"number": 903, "project": "stand", "status": "Needs attention"}),
    )
    .await;
    assert!(receipt.contains("updated"), "парковка в NA: {receipt}");
}

/// Снятие NA словом владельца; квитанция называет релей.
async fn clear_na(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    answer: &str,
    session: &str,
) -> String {
    let receipt = edit(
        http,
        port,
        token,
        json!({
            "number": 903, "project": "stand", "status": "In Progress",
            "owner_answer": answer, "session": session,
        }),
    )
    .await;
    assert!(
        receipt.contains("relayed to the feed as owner comment"),
        "релей в квитанции: {receipt}"
    );
    receipt
}

async fn wait_prompt(dir: &Path, text: &str, log: &Path) -> Duration {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if prompt_seen(dir, text) {
            return Duration::from_secs(0);
        }
        assert!(
            Instant::now() < deadline,
            "держатель не получил «{text}»\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::test]
async fn owner_answer_relay_wakes_foreign_holder_not_caller_echo_2789() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("owner-answer-relay-2789");
    let oauth_extra = "[oauth]\nissuer = \"http://127.0.0.1:{port}\"\nresource = \"http://127.0.0.1:{port}/mcp\"\npassword_env = \"UWUWU_OAUTH_LOGIN_PASSWORD\"\nfactory_actor_refs = [\"stand-factory\"]\n";
    let mut stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: oauth_extra,
            pre_state: None,
            server_env: &[(
                "UWUWU_MOCK_SEED",
                "Задачи stand:903:In Progress:high:0:classes=ft",
            )],
            capture_sessions: true,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let log = stand.dir.join("server.log");
    let ext_token = stand.token.clone();
    let factory_token = oauth_access_token_named(stand.port, "e2e", Some("stand-factory"))
        .await
        .expect("фабричный токен стенда");

    // Держатель: дев-сессия строки 903, активность устоялась.
    let deadline = Instant::now() + Duration::from_secs(60);
    let holder = loop {
        if let Some(ev) = last_event(&log, EV_SPAWN) {
            if ev["fields"]["number"] == 903 {
                if let Some(id) = ev["fields"]["session"].as_str() {
                    break id.to_string();
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "спавн держателя не дожил\n{}",
            log_tail(&log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    wait_settled(&http, stand.mock_port, &holder).await;

    // Нога внешнего клиента: мусорный session аргумент не читается,
    // релей под oauth-идентичностью; активность держателя — вперёд за
    // постом; держатель будится текстом ответа.
    park(&http, stand.port, &ext_token).await;
    wait_settled(&http, stand.mock_port, &holder).await;
    clear_na(&http, stand.port, &ext_token, EXT_TEXT, "garbage").await;
    bump_activity(&http, stand.mock_port, &holder).await;
    wait_prompt(&dir, EXT_TEXT, &log).await;

    // Нога фабричного вызывающего = сама сессия держателя: своё эхо
    // срезано, wakeup по тексту нет.
    wait_settled(&http, stand.mock_port, &holder).await;
    park(&http, stand.port, &ext_token).await;
    let wakes_before = wake_count(&log);
    clear_na(&http, stand.port, &factory_token, ECHO_TEXT, &holder).await;
    bump_activity(&http, stand.mock_port, &holder).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(
        !prompt_seen(&dir, ECHO_TEXT),
        "своё эхо фабричного вызывающего дошло до держателя"
    );
    assert_eq!(wake_count(&log), wakes_before, "эхо-будки нет");

    // Нога фабричного чужого вызывающего: метка чужой сессии,
    // активность держателя вперёд — держатель будится.
    wait_settled(&http, stand.mock_port, &holder).await;
    park(&http, stand.port, &ext_token).await;
    clear_na(
        &http,
        stand.port,
        &factory_token,
        FOREIGN_TEXT,
        "ses_caller2789stand",
    )
    .await;
    bump_activity(&http, stand.mock_port, &holder).await;
    wait_prompt(&dir, FOREIGN_TEXT, &log).await;

    restart_leg(&mut stand, &http, &holder, &dir, &log).await;
    drop(stand);
}

/// Нога рестарта serve (#2789): сервер поднимается на том же
/// state.json; внешний релей снова доходит до держателя.
async fn restart_leg(
    stand: &mut common::stand::Stand,
    http: &reqwest::Client,
    holder: &str,
    dir: &Path,
    log: &Path,
) {
    // Рестарт serve: сервер поднимается на том же state.json (реестр
    // восстанавливается boot-запросом из идентичности строки);
    // внешний релей снова будит держателя (событие wakeup.delivered —
    // capture-прокси рестарта не касается, промпт идёт моку напрямую).
    let wakes_before = wake_count(log);
    stand.server.kill().expect("стоп сервера");
    let _ = stand.server.wait();
    // Memory-hub рестарту комментарии не переживает: seen-курсор на
    // mockc-* из прошлого хаба срезал бы новую будилку по id-порядку.
    // На PG id комментариев живут в базе и курсор корректен; здесь
    // симулируем эту непрерывность сбросом seen строки (реестр
    // own-идентичностей в state.json при этом настоящий — boot читает его).
    let state_path = dir.join("state.json");
    let mut state: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).expect("state.json"))
            .expect("state JSON");
    if let Some(seen) = state.get_mut("seen").and_then(Value::as_object_mut) {
        seen.retain(|k, _| !k.contains(":903:"));
    }
    // Журнал клеймов сессий memory-hub рестарту тоже не переживает —
    // без сброса спавн-секций тик не спавнит нового держателя.
    for key in ["spawns", "spawn_loops"] {
        if let Some(section) = state.get_mut(key).and_then(Value::as_object_mut) {
            section.retain(|k, _| !k.contains(":903:"));
        }
    }
    std::fs::write(
        &state_path,
        serde_json::to_string_pretty(&state).expect("state запись"),
    )
    .expect("state.json запись");
    let exe = std::env::var("CARGO_BIN_EXE_uwuwu-server").expect("бинарь сервера");
    let append = std::fs::OpenOptions::new()
        .append(true)
        .open(log)
        .expect("лог append");
    let child = Command::new(exe)
        .env("UWUWU_SERVER_CONFIG", dir.join("config.toml"))
        .env("UWUWU_SERVER_STATE", dir.join("state.json"))
        .env("UWUWU_OAUTH_LOGIN_PASSWORD", "e2e")
        .env("UWUWU_OPENCODE_PASSWORD", "e2e")
        .env("GH_TOKEN", "e2e-dummy-token")
        .env("UWUWU_HUB_DRIVER", "memory")
        // Memory-hub рестарту не переживает строки: сид тот же — строка
        // рождается заново, журнал сессий и реестр читаются из state.json.
        .env(
            "UWUWU_MOCK_SEED",
            "Задачи stand:903:In Progress:high:0:classes=ft",
        )
        .env(
            "UWUWU_EXECUTOR_URL",
            format!("http://127.0.0.1:{}", stand.mock_port),
        )
        .env("RUST_LOG", "info")
        .stdout(Stdio::from(append.try_clone().expect("лог клон")))
        .stderr(Stdio::from(append))
        .spawn()
        .expect("рестарт сервера стенда");
    // Рестартнутый ребёнок — на Drop стенда не числится: убиваем сами
    // через утечку в Stand.server заменой поля.
    stand.server = child;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let ok = http
            .get(format!("http://127.0.0.1:{}/health", stand.port))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if ok {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "рестарт не поднялся\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let ext2 = oauth_access_token(stand.port, "e2e")
        .await
        .expect("токен после рестарта");
    wait_settled(http, stand.mock_port, holder).await;
    park(http, stand.port, &ext2).await;
    clear_na(http, stand.port, &ext2, RESTART_TEXT, "garbage").await;
    bump_activity(http, stand.mock_port, holder).await;
    // Первый тик после рестарта мог инициализировать seen-курсор
    // текущим хвостом (boot-семантика памяти) — второй цикл релея
    // обязан будить в любом случае.
    tokio::time::sleep(Duration::from_secs(15)).await;
    park(http, stand.port, &ext2).await;
    clear_na(
        http,
        stand.port,
        &ext2,
        "владелец: после рестарта второй ответ",
        "garbage",
    )
    .await;
    bump_activity(http, stand.mock_port, holder).await;
    // После рестарта журнал клеймов пуст: новый держатель спавнится
    // и получает хвост с релейным текстом в спавн-промпте (mock.log —
    // прямой канал мока, capture-прокси рестарт миновал). Плюс событие
    // wakeup.delivered, если тик успел разбудить и без спавна.
    let deadline = Instant::now() + Duration::from_secs(90);
    let mock_log = dir.join("mock.log");
    loop {
        let spawned = std::fs::read_to_string(log)
            .unwrap_or_default()
            .matches(EV_SPAWN)
            .count()
            >= 2;
        let delivered = wake_count(log) > wakes_before;
        let prompted = std::fs::read_to_string(&mock_log)
            .unwrap_or_default()
            .contains(RESTART_TEXT);
        if delivered || (spawned && prompted) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "после рестарта держатель не получил релейный текст\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

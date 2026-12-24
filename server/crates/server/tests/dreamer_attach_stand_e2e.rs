//! E2E #2961 (гейт UWUWU_E2E=1): attach-клиент UI двигает `time.updated`
//! карточки сессии без новых сообщений — посессионный дрим молчит; новое
//! сообщение после дрима будит носителя повторным прогоном.
//!
//!   1. после seed-тика сессия владельца вне задач получает ответ, стареет
//!      на 31 минуту —
//!      тик дримит (первый прогон, носитель заспавнен);
//!   2. ручка touch двигает карточку вперёд, хвост не тронут, ещё 31
//!      минута — два тика молчат, repeat-промпта носителю нет;
//!   3. новый ответ и ещё 31 минута — тик будит носителя («Repeat run»).

mod common;

use common::stand::{
    e2e_enabled, log_events, log_tail, spawn_stand, stand_dir, wait_log, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_TICK: &str = "tick.completed";
const EV_SPAWN: &str = "dreamer.spawned";
const EV_WAKE: &str = "dreamer.wakeup";
const IDLE_AGO_MS: u64 = 31 * 60_000;

/// POST на мок с JSON-телом; успех обязателен.
async fn mock_post(http: &reqwest::Client, port: u16, path: &str, body: Value) -> Value {
    let resp = http
        .post(format!("http://127.0.0.1:{port}{path}"))
        .json(&body)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("запрос к моку");
    assert!(resp.status().is_success(), "{path}: {}", resp.status());
    resp.json().await.expect("json мока")
}

/// Ждать, пока событий `event` в логе станет не меньше `n`.
async fn wait_count(log: &Path, event: &str, n: usize) {
    wait_log(
        Instant::now() + Duration::from_secs(180),
        log,
        event,
        || log_events(log, event).len() >= n,
    )
    .await;
}

#[tokio::test]
async fn attach_without_messages_is_silent_and_new_message_wakes_carrier() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("dreamer-attach-e2e");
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
    let log = dir.join("server.log");
    let http = reqwest::Client::new();
    // Seed #2302: первый полный тик помечает все живые сессии без прогона.
    wait_count(&log, "dreamer.sessions_seeded", 1).await;
    let born = Instant::now();

    // 1. Сессия владельца вне задач: ответ, затем 31 минута тишины.
    let id = mock_post(
        &http,
        stand.mock_port,
        "/api/session",
        json!({ "title": "чат владельца", "location": { "directory": "" } }),
    )
    .await["data"]["id"]
        .as_str()
        .expect("id сессии")
        .to_string();
    mock_post(
        &http,
        stand.mock_port,
        &format!("/api/session/{id}/prompt"),
        json!({ "text": "вопрос" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await; // MOCK_STEP_MS: финал хода
    mock_post(
        &http,
        stand.mock_port,
        &format!("/api/session/{id}/age"),
        json!({ "ms": IDLE_AGO_MS }),
    )
    .await;
    wait_count(&log, EV_SPAWN, 1).await;

    // 2. Attach: карточка вперёд без сообщения — два тика молчат.
    mock_post(
        &http,
        stand.mock_port,
        &format!("/api/session/{id}/touch"),
        json!({}),
    )
    .await;
    let ticks = log_events(&log, EV_TICK).len();
    wait_count(&log, EV_TICK, ticks + 2).await;
    assert_eq!(
        log_events(&log, EV_WAKE).len(),
        0,
        "attach без сообщений — тишина\n{}",
        log_tail(&log)
    );

    // 3. Новое сообщение после дрима: запас позиции 10 с, поэтому хвост
    //    должен отстоять от карточки первого рана больше 10 секунд.
    tokio::time::sleep(born + Duration::from_secs(13) - Instant::now()).await;
    mock_post(
        &http,
        stand.mock_port,
        &format!("/api/session/{id}/prompt"),
        json!({ "text": "ещё вопрос" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    mock_post(
        &http,
        stand.mock_port,
        &format!("/api/session/{id}/age"),
        json!({ "ms": IDLE_AGO_MS }),
    )
    .await;
    wait_count(&log, EV_WAKE, 1).await;
    assert_eq!(
        log_events(&log, EV_SPAWN).len(),
        1,
        "нового носителя нет — инвариант 1:1"
    );

    drop(stand);
}

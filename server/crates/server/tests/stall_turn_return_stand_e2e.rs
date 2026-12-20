//! E2E главного сценария #2793 (UWUWU_E2E=1): живой uwuwu-server +
//! mock_opencode держит dev-сессию строки 903 с мёртвым ходом (ручка
//! turn-outcome): эскалация возвращает строку в стадию комментарием
//! (stall.turn_returned, turn_returned=1, без Needs attention) и сбрасывает
//! раунд сталла (следующий эпизод снова идёт мягким пингом).
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test stall_turn_return_stand_e2e

mod common;

use common::stand::{
    e2e_enabled, log_tail, mcp_call, spawn_stand_tweaked, stand_dir, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_TICK: &str = "tick.completed";
const EV_RETURN: &str = "stall.turn_returned";
const EV_ESC: &str = "stall.escalated";
const EV_SOFT: &str = "stall.soft_pinged";
const TURN_FIELD: &str = "turn_returned";
const SOFT_FIELD: &str = "soft_pings";
const FLAG_FIELD: &str = "stall_flagged";

fn last_event(log: &Path, event: &str) -> Option<Value> {
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        (v["fields"]["event"] == event).then_some(v)
    })
}
fn all_events(log: &Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["fields"]["event"] == event)
        .collect()
}
async fn wait_for<F>(deadline: Instant, log: &Path, what: &str, mut cond: F)
where
    F: FnMut() -> bool,
{
    loop {
        if cond() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what} не наступило\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
#[tokio::test]
async fn dead_turn_returns_to_stage_instead_of_parking() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = stand_dir("stall-turn-return-stand-e2e");
    let stand = spawn_stand_tweaked(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:903:In Progress")],
            capture_sessions: false,
        },
        &|cfg| {
            for (from, to) in [
                (
                    "stall_soft_silence_ms = 900000",
                    "stall_soft_silence_ms = 1000",
                ),
                (
                    "stall_soft_every_ms = 1800000",
                    "stall_soft_every_ms = 1000",
                ),
                ("stall_max_pings = 2", "stall_max_pings = 1"),
            ] {
                *cfg = cfg.replace(from, to);
            }
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Спавн dev-сессии строки 903.
    let deadline = Instant::now() + Duration::from_secs(30);
    let session = loop {
        if let Some(s) = all_events(&server_log, EV_SPAWN)
            .last()
            .and_then(|v| v["fields"]["session"].as_str())
            .filter(|s| !s.is_empty())
        {
            break s.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "дев-спавн строки 903 не наступил\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };

    // 2. Терминальный мёртвый ход (idle failed + error; возраст 60 с —
    //    тишина глубока сразу).
    let resp = http
        .post(format!(
            "http://127.0.0.1:{}/api/session/{session}/turn-outcome",
            stand.mock_port
        ))
        .json(&json!({ "form": "idle_failed", "ms": 60_000 }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("turn-outcome handle");
    assert!(
        resp.status().is_success(),
        "ручка turn-outcome мока отказала: {}",
        resp.status()
    );

    // 3. Эскалация: возврат в стадию, не парковка.
    let deadline = Instant::now() + Duration::from_secs(60);
    wait_for(deadline, &server_log, "stall.turn_returned", || {
        let returned = all_events(&server_log, EV_TICK)
            .iter()
            .any(|v| v["fields"][TURN_FIELD].as_u64() == Some(1));
        last_event(&server_log, EV_RETURN).is_some() && returned
    })
    .await;
    let returned = last_event(&server_log, EV_RETURN).expect("stall.turn_returned");
    assert_eq!(
        returned["fields"]["error_kind"], "aborted",
        "возврат называет класс ошибки пробы: {returned}"
    );
    assert_eq!(
        returned["fields"]["delivery"], 1,
        "первый автоматический возврат эпизода: {returned}"
    );
    assert!(
        all_events(&server_log, EV_ESC).is_empty(),
        "парковки (stall.escalated) нет до возврата"
    );
    let row = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": 903, "project": "stand" }),
    )
    .await;
    assert!(
        row.contains("In Progress") && !row.contains("Needs attention"),
        "строка осталась в In Progress: {row}"
    );
    assert!(
        row.contains("Continue the task from where you stopped"),
        "коммент-причина с инструкцией продолжения на доске: {row}"
    );
    assert!(
        row.contains("error kind: aborted") && row.contains("automatic turn return 1 of 2"),
        "коммент возврата называет класс и номер доставки: {row}"
    );

    // 4. Раунд сталла сброшен: следующий эпизод снова идёт мягким
    //    пингом, а не немедленной парковкой.
    let deadline = Instant::now() + Duration::from_secs(40);
    wait_for(
        deadline,
        &server_log,
        "мягкий пинг после сброса раунда",
        || {
            all_events(&server_log, EV_TICK)
                .iter()
                .any(|v| v["fields"][SOFT_FIELD].as_u64().unwrap_or(0) >= 1)
        },
    )
    .await;
    assert!(
        all_events(&server_log, EV_ESC).is_empty(),
        "после возврата парковки нет — раунд сброшен"
    );
    let soft_tick = all_events(&server_log, EV_TICK)
        .into_iter()
        .find(|v| v["fields"][SOFT_FIELD].as_u64().unwrap_or(0) >= 1)
        .expect("тик мягкого пинга");
    assert_eq!(soft_tick["fields"][TURN_FIELD].as_u64(), Some(0));
    assert_eq!(soft_tick["fields"][FLAG_FIELD].as_u64(), Some(0));
    assert!(
        last_event(&server_log, EV_SOFT).is_some(),
        "мягкий пинг после сброса раунда залогирован"
    );
}

//! E2E главного сценария #2793 (UWUWU_E2E=1): живой uwuwu-server +
//! mock_opencode держит dev-сессию строки 903 с мёртвым ходом (ручка
//! turn-outcome): эскалация возвращает строку в стадию комментарием
//! (stall.turn_returned, turn_returned=1, без Needs attention) и сбрасывает
//! раунд сталла — следующий эпизод после возврата снова идёт мягким
//! пингом, а не парковкой. Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server
//! --test stall_turn_return_stand_e2e

mod common;

use common::stand::{
    e2e_enabled, last_log_event, log_events, log_events_after, mcp_call, spawn_stand_tweaked,
    stand_dir, wait_log, StandOptions,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_TICK: &str = "tick.completed";
const EV_RETURN: &str = "stall.turn_returned";
const EV_ESC: &str = "stall.escalated";
const EV_SOFT: &str = "stall.soft_pinged";
const TURN_FIELD: &str = "turn_returned";
const SOFT_FIELD: &str = "soft_pings";
const FLAG_FIELD: &str = "stall_flagged";

fn soft_tick(v: &Value) -> bool {
    v["fields"][SOFT_FIELD].as_u64().unwrap_or(0) >= 1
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
    let log = stand.dir.join("server.log");

    // 1. Спавн dev-сессии строки 903.
    let deadline = Instant::now() + Duration::from_secs(30);
    wait_log(deadline, &log, "дев-спавн строки 903", || {
        log_events(&log, EV_SPAWN)
            .last()
            .and_then(|v| v["fields"]["session"].as_str())
            .is_some_and(|s| !s.is_empty())
    })
    .await;
    let session = log_events(&log, EV_SPAWN)
        .last()
        .and_then(|v| v["fields"]["session"].as_str())
        .expect("сессия спавна")
        .to_string();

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
    wait_log(deadline, &log, "stall.turn_returned", || {
        last_log_event(&log, EV_RETURN).is_some()
            && log_events(&log, EV_TICK)
                .iter()
                .any(|v| v["fields"][TURN_FIELD].as_u64() == Some(1))
    })
    .await;
    let returned = last_log_event(&log, EV_RETURN).expect("stall.turn_returned");
    assert_eq!(
        returned["fields"]["error_kind"], "aborted",
        "возврат называет класс ошибки пробы: {returned}"
    );
    assert_eq!(
        returned["fields"]["delivery"], 1,
        "первый автоматический возврат эпизода: {returned}"
    );
    assert!(
        log_events(&log, EV_ESC).is_empty(),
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
    let header = row.lines().next().unwrap_or_default();
    assert!(
        header.ends_with(" — In Progress"),
        "шапка карточки не в In Progress (статус из шапки до комментариев): {header}"
    );
    assert!(
        row.contains("Continue the task from where you stopped"),
        "коммент-причина с инструкцией продолжения на доске: {row}"
    );
    assert!(
        row.contains("error kind: aborted") && row.contains("automatic turn return 1 of 2"),
        "коммент возврата называет класс и номер доставки: {row}"
    );

    // 4. Раунд сталла сброшен: тик ПОСЛЕ возврата снова идёт мягким
    //    пингом (soft_pings >= 1), а не немедленной парковкой. Ждём его
    //    или эскалацию после возврата; ассертим именно на послерубежном
    //    тике: turn_returned=0, stall_flagged=0, парковки нет.
    let deadline = Instant::now() + Duration::from_secs(60);
    wait_log(
        deadline,
        &log,
        "мягкий пинг после возврата",
        || {
            log_events_after(&log, EV_TICK, EV_RETURN)
                .iter()
                .any(soft_tick)
                || !log_events_after(&log, EV_ESC, EV_RETURN).is_empty()
        },
    )
    .await;
    let esc_after = log_events_after(&log, EV_ESC, EV_RETURN);
    assert!(
        esc_after.is_empty(),
        "после возврата парковки нет — раунд сброшен: {esc_after:?}"
    );
    let soft_tick = log_events_after(&log, EV_TICK, EV_RETURN)
        .into_iter()
        .find(soft_tick)
        .expect("тик мягкого пинга после возврата");
    assert_eq!(
        soft_tick["fields"][TURN_FIELD].as_u64(),
        Some(0),
        "тик после возврата без повторного возврата: {soft_tick}"
    );
    assert_eq!(
        soft_tick["fields"][FLAG_FIELD].as_u64(),
        Some(0),
        "тик после возврата без парковки: {soft_tick}"
    );
    assert!(
        !log_events_after(&log, EV_SOFT, EV_RETURN).is_empty(),
        "мягкий пинг после возврата залогирован"
    );
}

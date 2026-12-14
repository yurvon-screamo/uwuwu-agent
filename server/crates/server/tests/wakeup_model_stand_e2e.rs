//! E2E главного сценария #1923 (гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) будит живую сессию,
//! которая держит модель старой карты (#1919), и меняет её по текущей
//! карте ДО доставки промпта.
//!
//! Сценарий:
//!   1. boot: спавн дев-сессии строки 903 (seed памяти) с моделью карты;
//!   2. через control-ручку мока сессия получает stale-модель — так
//!      воспроизводится сессия, рождённая до смены карты (сервер читает
//!      карту один раз при старте, hot-reload здесь не практикуется);
//!   3. свежий коммент владельца wakeup'ит строку: в capture-проке
//!      POST /api/session/{id}/model с моделью карты идёт ДО POST /prompt,
//!      GET /session/{id} после — новая модель, event wakeup.model_actualized
//!      адресован строке 903;
//!   4. повторный wakeup при совпадающей модели не шлёт второй POST /model
//!      (идемпотентность — адаптер сверяет модель через GET /session).
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test wakeup_model_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, stand_dir, StandOptions};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const EV_SPAWN: &str = "spawn.done";
const EV_ACTUALIZED: &str = "wakeup.model_actualized";
const EV_WAKE: &str = "wakeup.delivered";
/// Цель актуализации — стендовая фикстура memory-источника (#2475):
/// developer → flash `test/flash-model#high`.
const TARGET: &str = "test/flash-model";
const VARIANT: &str = "high";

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

/// Записи capture-прокси (method/path/body) по данному пути.
fn captured(dir: &Path, suffix: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join("capture.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let rec: Value = serde_json::from_str(line).ok()?;
            rec["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with(suffix)
                .then_some(rec)
        })
        .collect()
}

/// PUT-аналог смены модели извне: control-ручка мока ставит сессию в
/// состояние «модель до смены карты», минуя сервер (и capture-прокси).
async fn set_stale_model(mock_port: u16, session: &str) {
    let resp = reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{mock_port}/api/session/{session}/model"
        ))
        .json(&json!({ "model": {
            "providerID": "p", "id": "stale-map", "variant": VARIANT
        }}))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("stale model control");
    assert!(
        resp.status().is_success(),
        "ручка stale-модели отказала: {}",
        resp.status()
    );
}

/// Модель сессии в живой форме GET /api/session/{id}.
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

/// Plain-ход мока завершается отложенной задачей (step_ms): она двигает
/// updated_ms ВПЕРЁД после спавн-промпта. Комментарий, отправленный в
/// это окно, навсегда младше активности — срез #1204 навсегда считает
/// его своим эхом. Ждём устоявшейся активности (updated стабилен между
/// двумя пробами), и только потом постим первый коммент.
async fn wait_session_activity_settled(http: &reqwest::Client, mock_port: u16, session: &str) {
    let mut last_updated: Option<u64> = None;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let resp = http
            .get(format!(
                "http://127.0.0.1:{mock_port}/api/session/{session}"
            ))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("GET session (activity settle)");
        let updated = resp
            .json::<Value>()
            .await
            .expect("GET session JSON (activity settle)")["time"]["updated"]
            .as_u64()
            .unwrap_or(0);
        if last_updated == Some(updated) && updated > 0 {
            return;
        }
        last_updated = Some(updated);
        assert!(
            Instant::now() < deadline,
            "активность сессии не устоялась — plain-ход мока не завершён"
        );
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

#[tokio::test]
async fn wakeup_switches_stale_live_session_model_before_prompt() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let dir = stand_dir("wakeup-model-stand-e2e");
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:903:In Progress")],
            capture_sessions: true,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Дев-сессия строки 903 со спавн-моделью карты.
    let deadline = Instant::now() + Duration::from_secs(40);
    let session = loop {
        if let Some(event) = last_event(&server_log, EV_SPAWN) {
            if let Some(id) = event["fields"]["session"].as_str() {
                break id.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "дев-спавн строки 903 не дожил\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let initial = session_model(&http, stand.mock_port, &session).await;
    assert_eq!(
        initial["providerID"], "test",
        "модель карты в спавне: {initial}"
    );

    // 2. Сессия рождена до смены карты: stale-модель на исполнителе.
    set_stale_model(stand.mock_port, &session).await;
    let stale = session_model(&http, stand.mock_port, &session).await;
    assert_eq!(stale["id"], "stale-map", "stale-модель поставлена: {stale}");
    // Тот же инвариант, что в novariant-тесте ниже: plain-ход спавна мог
    // ещё не завершить отложенный шаг (updated_ms сдвинется вперёд) —
    // коммент в это окно срез эха унесёт навсегда. Ждём устоявшейся
    // активности перед первым комментом.
    wait_session_activity_settled(&http, stand.mock_port, &session).await;

    // 3. Свежий коммент владельца wakeup'ит живую сессию.
    let comment = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_comment",
        json!({"number": 903, "text": "продолжай с актуальной моделью", "project": "stand"}),
    )
    .await;
    assert!(
        comment.contains("comment posted"),
        "коммент не опубликован: {comment}"
    );

    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let switched = captured(&stand.dir, "/model")
            .iter()
            .any(|rec| rec["body"]["model"]["id"].as_str() == Some("flash-model"));
        if switched && last_event(&server_log, EV_WAKE).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "wakeup со сменой модели не дошёл\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    let actualized = last_event(&server_log, EV_ACTUALIZED).expect("event актуализации модели");
    assert_eq!(
        actualized["fields"]["number"], 903,
        "event адресован строке"
    );
    assert_eq!(
        actualized["fields"]["model"], TARGET,
        "event несёт provider/id карты: {actualized}"
    );
    assert_eq!(
        actualized["fields"]["variant"], VARIANT,
        "event несёт вариант карты: {actualized}"
    );
    let after = session_model(&http, stand.mock_port, &session).await;
    assert_eq!(after["providerID"], "test", "модель после wakeup: {after}");
    assert_eq!(after["id"], "flash-model", "модель после wakeup: {after}");
    assert_eq!(after["variant"], VARIANT, "вариант после wakeup: {after}");

    // Порядок: POST /model строго до POST /prompt в этом же wakeup.
    let cap = std::fs::read_to_string(stand.dir.join("capture.jsonl")).unwrap_or_default();
    let records: Vec<Value> = cap
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let switch_at = records.iter().position(|r| {
        r["path"].as_str().unwrap_or_default().ends_with("/model")
            && r["body"]["model"]["id"].as_str() == Some("flash-model")
    });
    let prompt_at = records.iter().position(|r| {
        r["path"].as_str().unwrap_or_default().ends_with("/prompt")
            && r["body"]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Wakeup: new comments")
    });
    assert!(
        switch_at.is_some_and(|s| prompt_at.is_some_and(|p| s < p)),
        "смена модели до доставки промпта: switch={switch_at:?} prompt={prompt_at:?}"
    );

    // 4. Повторный wakeup: та же модель — второго POST /model нет.
    // Wakeup-промпт первого раунда — plain-ход с тем же отложенным шагом:
    // повторный коммент только после устоявшейся активности.
    wait_session_activity_settled(&http, stand.mock_port, &session).await;
    let before_repeat = captured(&stand.dir, "/model").len();
    let repeat = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_comment",
        json!({"number": 903, "text": "ещё коммент", "project": "stand"}),
    )
    .await;
    assert!(
        repeat.contains("comment posted"),
        "повторный коммент не опубликован: {repeat}"
    );
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        if captured(&stand.dir, "/prompt")
            .iter()
            .filter(|rec| {
                rec["body"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("Wakeup: new comments")
            })
            .count()
            >= 2
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "повторный wakeup не дошёл\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(
        captured(&stand.dir, "/model").len(),
        before_repeat,
        "совпадающая модель — без второго POST /model"
    );

    drop(stand);
}

/// Карта без варианта (#2475 — через env моделей memory-источника):
/// живой opencode отдаёт `"variant":"default"`, поэтому совпадающая
/// модель не должна вызывать POST /model ни на первом, ни на повторном
/// wakeup (иначе лента сессии сдвигается каждый poll-тик).
const MODELS_NO_VARIANT_JSON: &str = "{\"aliases\":{\"flash\":\"test/flash-model\",\"common\":\"test/common-model\",\"smart\":\"test/smart-model\"},\"assignments\":{\"default\":\"common\",\"developer\":\"flash\",\"plan-reviewer\":\"smart\",\"code-quality-reviewer\":\"smart\",\"tester\":\"flash\",\"test-reviewer\":\"smart\",\"analyst\":\"common\",\"analyst-reviewer\":\"common\",\"dreamer\":\"smart\"}}";

#[tokio::test]
async fn wakeup_without_variant_does_not_loop_model_switch() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let dir = stand_dir("wakeup-novariant-stand-e2e");
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[
                ("UWUWU_MOCK_SEED", "Задачи stand:903:In Progress"),
                ("UWUWU_MEMORY_MODELS_JSON", MODELS_NO_VARIANT_JSON),
            ],
            capture_sessions: true,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    let deadline = Instant::now() + Duration::from_secs(40);
    let session = loop {
        if let Some(event) = last_event(&server_log, EV_SPAWN) {
            if let Some(id) = event["fields"]["session"].as_str() {
                break id.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "дев-спавн строки 903 не дожил\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let spawned = session_model(&http, stand.mock_port, &session).await;
    assert_eq!(
        spawned["variant"], "default",
        "живая форма модели без #variant: {spawned}"
    );
    for text in ["первый коммент", "второй коммент"] {
        // Перед каждым комментом: предыдущий wakeup-промпт — plain-ход с
        // отложенным шагом, активность после него ещё сдвинется.
        wait_session_activity_settled(&http, stand.mock_port, &session).await;
        let comment = mcp_call(
            &http,
            stand.port,
            &stand.token,
            "task_comment",
            json!({"number": 903, "text": text, "project": "stand"}),
        )
        .await;
        assert!(
            comment.contains("comment posted"),
            "коммент не опубликован: {comment}"
        );
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            if last_event(&server_log, EV_WAKE).is_some()
                && captured(&stand.dir, "/prompt")
                    .iter()
                    .filter(|rec| {
                        rec["body"]["text"]
                            .as_str()
                            .unwrap_or_default()
                            .contains("Wakeup: new comments")
                    })
                    .count()
                    >= if text == "первый коммент" {
                        1
                    } else {
                        2
                    }
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "wakeup «{text}» не дошёл\n{}",
                log_tail(&server_log)
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    assert!(
        captured(&stand.dir, "/model").is_empty(),
        "карта без #variant не шлёт POST /model при совпадающей модели"
    );

    drop(stand);
}

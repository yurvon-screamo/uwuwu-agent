//! E2E главного сценария #1857 (гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) держит строку с
//! незавершённой ручной компакцией БЕЗ пингов/эскалации/парковки и
//! возвращает старую механику после завершения компакции — класс
//! инцидента вечера 30.11 (живые ревью-сессии с running-компакцией
//! читались сталл-детектом как мёртвый сталл, 18 эскалаций за час).
//!
//! Сценарий:
//!   1. boot: спавн дев-сессии строки 903 (seed памяти);
//!   2. running-компакция возраста 20 мин (> мягкого гейта 15 мин)
//!      становится свежайшим сообщением хвоста: stall.compaction_running
//!      на строку, tick.completed compaction_running=1, пингов/эскалаций
//!      нет, строка не паркуется;
//!   3. сигнал персистентен: на следующем тике компакция всё ещё
//!      классифицируется, строка всё ещё не в Needs attention;
//!   4. маркер снят (компакция завершилась): старая механика — мягкий
//!      пинг idle-сессии; парковки не было за весь прогон.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test compaction_stall_stand_e2e
//! Длительность ~2 мин (poll_sec=10: сигналы в первых тиках, фазы без TTL).

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

/// Каноны стенда: имена событий и литералы лога/контракта — строковые
/// константы на модуле (прецедент quota_limit_pause_stand_e2e).
const EV_SPAWN: &str = "spawn.done";
const EV_TICK: &str = "tick.completed";
const EV_COMPACTION: &str = "stall.compaction_running";
const EV_SOFT: &str = "stall.soft_pinged";
const EV_ESC: &str = "stall.escalated";
const EV_PING: &str = "stall.ping";
const NEEDS: &str = "Needs attention";
const COMM: &str = "--- comments (latest ";
const IN_PROGRESS: &str = "In Progress";
const PROJECT_STAND: &str = "stand";
const TICK_FIELD: &str = "compaction_running";
const COMPACTION_AGE_MS: u64 = 20 * 60 * 1000; // > мягкого гейта 15 мин

/// Событие в JSON-логе сервера: последняя строка, где `fields.event`
/// равен искомому (None — события не было).
fn last_event(log: &Path, event: &str) -> Option<Value> {
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().find_map(|line| {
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

/// Компакция-ручка мока: {"ms": age} — маркер поставлен, {"ms": 0} — снят.
async fn set_compaction(mock_port: u16, session: &str, ms: u64) {
    let resp = reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{mock_port}/api/session/{session}/compaction"
        ))
        .json(&json!({ "ms": ms }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("compaction handle");
    assert!(
        resp.status().is_success(),
        "компакция-ручка мока отказала: {}",
        resp.status()
    );
}

#[tokio::test]
async fn compaction_running_holds_row_then_releases_when_marker_clears() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let dir = std::env::temp_dir().join(format!("compaction-stand-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "stand:903:In Progress")],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Спавн дев-сессии строки 903.
    let deadline = Instant::now() + Duration::from_secs(30);
    let session = loop {
        let text = std::fs::read_to_string(&server_log).unwrap_or_default();
        match text.lines().find_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            (v["fields"]["event"] == EV_SPAWN).then(|| v["fields"]["session"].clone())
        }) {
            Some(s) if !s.is_null() => break s.as_str().expect("session id").to_string(),
            _ => {
                assert!(
                    Instant::now() < deadline,
                    "дев-спавн строки 903 не дожил\n{}",
                    log_tail(&server_log)
                );
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    };

    // 2. Незавершённая ручная компакция: маркер — свежайшее сообщение
    //    хвоста; маркер несёт возраст сам (created = now - 20 мин), тишина
    //    глубока сразу. Порядок ручек — маркер ДО старения (ревью #1857
    //    Low-6): пока маркер стоит, гейт держит строку, и тик между
    //    запросами не видит глубокую тишину без маркера (флейк-окно
    //    устранено). Старение (reply/idle на 20 мин назад) нужно для
    //    фазы возобновления: после снятия маркера тишина остаётся
    //    глубокой — уходит мягкий пинг (прецедент quota-e2e).
    set_compaction(stand.mock_port, &session, COMPACTION_AGE_MS).await;
    let age: reqwest::Response = http
        .post(format!(
            "http://127.0.0.1:{}/api/session/{}/age",
            stand.mock_port, session
        ))
        .json(&json!({ "ms": COMPACTION_AGE_MS }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("age session");
    assert!(age.status().is_success(), "ручка age мока отказала");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let signal = last_event(&server_log, EV_COMPACTION);
        let tick_ok = last_event(&server_log, EV_TICK)
            .map(|t| t["fields"][TICK_FIELD].as_u64() == Some(1))
            .unwrap_or(false);
        if signal.is_some() && tick_ok {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "компакция-сигнал не наступил на маркере\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let signal = last_event(&server_log, EV_COMPACTION).expect("компакция-событие");
    assert_eq!(signal["fields"]["number"], 903, "сигнал адресован строке");
    let text = std::fs::read_to_string(&server_log).unwrap_or_default();
    assert!(
        !text.contains(EV_SOFT)
            && !text.contains(EV_ESC)
            && !text.contains(&format!("{EV_PING}\"")),
        "на компакции пинг/эскалация невозможны"
    );

    // 3. Персистентность: следующий тик держит класс (сигнал повторяется),
    //    строка жива.
    let ticks_at_signal = count_event(&server_log, EV_TICK);
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        if count_event(&server_log, EV_TICK) >= ticks_at_signal + 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "компакция-пауза не пережила два тика\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert!(
        count_event(&server_log, EV_COMPACTION) >= 2,
        "компакция-класс персистентен: сигнал на каждом сталл-решении"
    );
    let row = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": 903, "project": PROJECT_STAND }),
    )
    .await;
    assert!(
        row.contains(IN_PROGRESS) && !row.contains(NEEDS),
        "компакция не меняет статус строки: {row}"
    );
    assert!(
        !row.contains(COMM),
        "компакция не пишет комментариев в строку: {row}"
    );

    // 4. Компакция завершилась (маркер снят) — старая механика: мягкий
    //    пинг idle-сессии; парковки за прогон не было.
    set_compaction(stand.mock_port, &session, 0).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if last_event(&server_log, EV_SOFT).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "после снятия маркера механика не возобновилась\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let row = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": 903, "project": PROJECT_STAND }),
    )
    .await;
    assert!(
        row.contains(IN_PROGRESS) && !row.contains(NEEDS),
        "парковки за весь прогон нет: {row}"
    );

    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

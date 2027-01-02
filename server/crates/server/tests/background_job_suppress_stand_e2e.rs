//! E2E главного сценария #1823 (гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, executor = mock_opencode) подавляет сталл-проход
//! при живом фоновом джобе сессии без пингов/эскалации и возвращается
//! к механике после завершения джоба — то, что тестировщик гонял руками.
//!
//! Сценарий (главный путь «живой фон не эскалируется»):
//!   1. строка 903 In Progress, дев-спавн, сессия состарена за мягкий
//!      гейт (20 мин); MOCK_JOBS_FILE — running shell-джоб возрастом
//!      ~20 мин (моложе горизонта 1 ч);
//!   2. сталл-проход подавлен: `stall.live_job_suppressed` на строку,
//!      tick.completed live_job_suppressed=1, пингов/эскалаций нет,
//!      строка не паркуется;
//!   3. файл джобов переписан в `{data: []}` (джоб завершился) —
//!      пауза после джоба короче мягкого порога пропускается по памяти
//!      (`stall.live_job_recent`, uwuwu#3009 срез 3), после окна памяти
//!      детектор шлёт обычный мягкий пинг. Порог стенда уменьшен до
//!      30 с (tweak конфига), иначе окно памяти — 15 минут прод-порога.
//!
//! Мок читает файл выдачи на каждый GET /api/experimental/job
//! (MOCK_JOBS_FILE наследуется моком из env стенда) — флип
//! «джоб есть/джоба нет» без рестарта мока.

mod common;

use common::stand::{
    e2e_enabled, log_tail, mcp_call, spawn_stand_tweaked, stand_dir, StandOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};
/// Каноны стенда: имена событий и счётчиков — строковые константы на
/// модуле (дрейф spelling красит компиляцию, а не молчит).
const EV_SPAWN: &str = "spawn.done";
const EV_TICK: &str = "tick.completed";
const EV_SUPPRESSED: &str = "stall.live_job_suppressed";
const EV_SOFT: &str = "stall.soft_pinged";
const EV_ESC: &str = "stall.escalated";
const EV_RECENT: &str = "stall.live_job_recent";
const EV_PING: &str = "stall.ping";
const TICK_FIELD: &str = "live_job_suppressed";
const PROJECT_STAND: &str = "stand";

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

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Выдача с молодым running-джобом (started N мин назад — моложе часа).
fn young_job_body(age_min: u64) -> String {
    json!({
        "data": [{
            "kind": "shell", "id": "job_e2e", "sessionID": "ses_e2e",
            "status": "running", "title": "cargo test --workspace",
            "time": { "started": now_ms().saturating_sub(age_min * 60_000) },
            "shellID": "sh_e2e", "command": "cargo test --workspace"
        }]
    })
    .to_string()
}

#[tokio::test]
async fn background_job_suppresses_stall_then_releases_when_job_ends() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }

    let dir = stand_dir("jobs-stand-e2e");

    // Файл выдачи мока: молодой running-джоб (20 мин). Env наследуется
    // mock-процессом из стенда (Command наследует окружение).
    let jobs_file = dir.join("jobs.json");
    std::fs::write(&jobs_file, young_job_body(20)).expect("jobs file");
    std::env::set_var("MOCK_JOBS_FILE", &jobs_file);

    let stand = spawn_stand_tweaked(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", "Задачи stand:903:In Progress")],
            capture_sessions: false,
        },
        &|cfg: &mut String| {
            // Окно памяти среза 3 меряется мягким порогом: продовые 15 мин
            // стенд не высиживает — порог этого стенда 30 с.
            let tweaked = cfg.replace(
                "stall_soft_silence_ms = 900000",
                "stall_soft_silence_ms = 30000",
            );
            assert!(
                tweaked != *cfg,
                "ключ мягкого порога не найден в RUNTIME_CFG стенда"
            );
            *cfg = tweaked;
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    // 1. Дев-спавн строки 903; сессию состариваем за мягкий гейт тишины.
    let deadline = Instant::now() + Duration::from_secs(60);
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
    let age: reqwest::Response = http
        .post(format!(
            "http://127.0.0.1:{}/api/session/{}/age",
            stand.mock_port, session
        ))
        .json(&json!({ "ms": 20 * 60 * 1000 })) // 20 мин > мягкого гейта 15 мин
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("age session");
    assert!(age.status().is_success(), "ручка age мока отказала");

    // 2. Живой молодой джоб: подавление без пингов и паркинга.
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let suppressed = last_event(&server_log, EV_SUPPRESSED);
        let tick_ok = last_event(&server_log, EV_TICK)
            .map(|t| t["fields"][TICK_FIELD].as_u64() == Some(1))
            .unwrap_or(false);
        if suppressed.is_some() && tick_ok {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "подавление живого джоба не наступило\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let suppressed = last_event(&server_log, EV_SUPPRESSED).expect("событие подавления");
    assert_eq!(
        suppressed["fields"]["number"], 903,
        "подавление адресовано строке"
    );
    assert_eq!(
        count_event(&server_log, EV_SOFT),
        0,
        "мягкий пинг не уходит на живом джобе"
    );
    assert_eq!(count_event(&server_log, EV_PING), 0, "коммент-пинга нет");
    assert_eq!(count_event(&server_log, EV_ESC), 0, "эскалации нет");

    // Чистота: строка не паркуется, комментариев нет (пинги не пишутся).
    let row = mcp_call(
        &http,
        stand.port,
        &stand.token,
        "task_get",
        json!({ "number": 903, "project": PROJECT_STAND }),
    )
    .await;
    assert!(
        row.contains("In Progress") && !row.contains("Needs attention"),
        "подавление не меняет статус строки: {row}"
    );

    // 3. Джоб завершился: файл пуст — сначала пропуск по памяти
    // (`stall.live_job_recent`), после окна мягкого порога (30 с стенда)
    // детектор шлёт мягкий пинг.
    std::fs::write(&jobs_file, "{\"data\":[]}").expect("clear jobs file");
    let soft_before = count_event(&server_log, EV_SOFT);
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if count_event(&server_log, EV_SOFT) > soft_before {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "детектор не сработал после завершения джоба\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    assert!(
        count_event(&server_log, EV_RECENT) >= 1,
        "после конца джоба был пропуск по памяти (uwuwu#3009 срез 3)"
    );

    // Чистота стенда: мок-файл снят из окружения.
    std::env::remove_var("MOCK_JOBS_FILE");
    drop(stand);
}

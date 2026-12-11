//! E2E среза B (#1933, #2163): пара классов `Direct` + укороченная
//! глубина (`classes=direct+ft` — легаси-алиас глубины Fast) на живой
//! строке — тик объясняет причину одним комментом и паркует строку в
//! Needs attention; строка снимается с тика.
//! Пара приходит сидом стенда: инвариант записи (create и `task_edit`)
//! её не пропускает — владелец ставит её в UI доски.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test class_conflict_stand_e2e

mod common;

use common::stand::{e2e_enabled, log_tail, mcp_call, spawn_stand, StandOptions, BEARER};
use serde_json::json;
use std::time::{Duration, Instant};

const SEED: &str = "stand:903:In Progress:high:0:classes=direct+ft";

#[tokio::test]
async fn class_pair_is_explained_once_and_parked() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("class-conflict-stand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stand = spawn_stand(
        &dir,
        StandOptions {
            mock_env: &[],
            config_extra: "",
            pre_state: None,
            server_env: &[("UWUWU_MOCK_SEED", SEED)],
            capture_sessions: false,
        },
    )
    .await;
    let http = reqwest::Client::new();
    let server_log = stand.dir.join("server.log");

    let deadline = Instant::now() + Duration::from_secs(90);
    let card = loop {
        let card = mcp_call(
            &http,
            stand.port,
            BEARER,
            "task_get",
            json!({"number": 903, "project": "stand"}),
        )
        .await;
        if card.contains("— Needs attention") {
            break card;
        }
        assert!(
            Instant::now() < deadline,
            "пара не припаркована\n{card}\n{}",
            log_tail(&server_log)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    assert_eq!(
        card.matches("Классы строки противоречат друг другу")
            .count(),
        1,
        "ровно одно объяснение в ленте: {card}"
    );
    assert!(
        card.contains("`Depth=full`") && card.contains("`Direct`") && card.contains("In Progress"),
        "объяснение называет поле глубины, direct и рецепт: {card}"
    );
    let log = std::fs::read_to_string(&server_log).unwrap_or_default();
    assert!(
        log.contains("\"event\":\"row.classes_conflict\""),
        "событие парковки пары в журнале\n{}",
        log_tail(&server_log)
    );

    // Стенд не удаляет каталог сам — тест убирает свой стенд (прецедент
    // wakeup_model_stand_e2e): иначе каждый прогон оставляет логи и
    // state.json в /tmp.
    drop(stand);
    let _ = std::fs::remove_dir_all(&dir);
}

//! Живой прогон контура управления OAuth-подключениями (#2375,
//! гейт UWUWU_E2E=1): настоящий сервер на локальном стенде с
//! тестовым реестром — кука гейта открывает список, регистрация
//! из UI-контура показывает секрет один раз, удаление чистит
//! реестр без рестарта. Боевой периметр не трогается.

mod common;

use common::stand::{e2e_enabled, spawn_stand, stand_dir, StandOptions};
use serde_json::json;

#[tokio::test]
async fn oauth_admin_live_run() {
    if !e2e_enabled() {
        return;
    }
    let dir = stand_dir("oauth-admin-2375");
    let stand = spawn_stand(
        &dir,
        StandOptions {
            config_extra: "",
            server_env: &[("UWUWU_OPENCODE_GATE", "oc_gate=probe-hash")],
            pre_state: None,
            capture_sessions: false,
            mock_env: &[],
        },
    )
    .await;
    let base = format!("http://127.0.0.1:{}/api/oauth-clients", stand.port);
    let client = reqwest::Client::new();

    // Без куки гейта — 401, реестр не отдаётся.
    let res = client.get(&base).send().await.expect("get");
    assert_eq!(res.status(), 401, "без куки закрыто");

    // Регистрация тестового подключения кукой гейта.
    let res = client
        .post(&base)
        .header("cookie", "oc_gate=probe-hash")
        .json(&json!({
            "name": "Живой пробник",
            "redirect_uris": ["https://example.com/cb"]
        }))
        .send()
        .await
        .expect("post");
    assert_eq!(res.status(), 201, "регистрация создана");
    let created: serde_json::Value = res.json().await.expect("json");
    let client_id = created["client_id"]
        .as_str()
        .expect("client_id")
        .to_string();
    assert!(
        created["client_secret"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "секрет выдан один раз: {created}"
    );

    // Список виден из стора, секретов в нём нет.
    let res = client
        .get(&base)
        .header("cookie", "oc_gate=probe-hash")
        .send()
        .await
        .expect("list");
    let list: serde_json::Value = res.json().await.expect("list json");
    assert!(!list.to_string().contains("client_secret"), "{list}");
    assert!(
        list["clients"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["client_id"] == client_id),
        "наше подключение в списке: {list}"
    );

    // Удаление без рестарта: список снова пуст.
    let res = client
        .delete(format!("{base}/{client_id}"))
        .header("cookie", "oc_gate=probe-hash")
        .send()
        .await
        .expect("delete");
    assert_eq!(res.status(), 200, "удаление");
    let res = client
        .get(&base)
        .header("cookie", "oc_gate=probe-hash")
        .send()
        .await
        .expect("list2");
    let list: serde_json::Value = res.json().await.expect("list2 json");
    assert!(
        !list["clients"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["client_id"] == client_id),
        "удалённое подключение исчезло из списка: {list}"
    );
}

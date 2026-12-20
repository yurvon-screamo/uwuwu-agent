//! Контракт ручки мока `POST /api/session/{id}/turn-outcome` (#2793):
//! неизвестный/отсутствующий `form` — 400 без подмены на idle_failed;
//! `{"clear": true}` снимает терминальный хвост и возвращает обычный.

mod common;

use common::{create_session_with, spawn_mock, wait_ready};
use serde_json::{json, Value};

async fn get_tail(http: &reqwest::Client, base: &str, id: &str) -> Value {
    http.get(format!(
        "{base}/api/session/{id}/message?limit=25&order=desc"
    ))
    .send()
    .await
    .expect("message tail")
    .json()
    .await
    .expect("message tail json")
}

async fn post_outcome(
    http: &reqwest::Client,
    base: &str,
    id: &str,
    body: Value,
) -> reqwest::Response {
    http.post(format!("{base}/api/session/{id}/turn-outcome"))
        .json(&body)
        .send()
        .await
        .expect("turn-outcome handle")
}

fn head_id(tail: &Value) -> String {
    tail["data"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn unknown_or_missing_form_is_rejected_without_terminal_tail() {
    let (base, _mock) = spawn_mock(&[]);
    wait_ready(&base).await;
    let http = reqwest::Client::new();
    let id = create_session_with(&base, &http, json!({ "title": "handle probe" })).await;
    let plain = get_tail(&http, &base, &id).await;
    assert!(
        head_id(&plain).starts_with("msg_idle_"),
        "до ручки хвост обычный idle: {plain}"
    );
    for body in [json!({ "form": "idle_fialed", "ms": 0 }), json!({})] {
        let resp = post_outcome(&http, &base, &id, body.clone()).await;
        assert_eq!(
            resp.status().as_u16(),
            400,
            "неизвестный/отсутствующий form обязан быть 400 ({body})"
        );
        let err: Value = resp.json().await.expect("json 400");
        assert_eq!(err["error"], "unknown form", "400 называет причину: {err}");
        let tail = get_tail(&http, &base, &id).await;
        assert!(
            head_id(&tail).starts_with("msg_idle_"),
            "после 400 терминальный хвост не записан ({body}): {tail}"
        );
    }
}

#[tokio::test]
async fn clear_turn_outcome_restores_plain_tail() {
    let (base, _mock) = spawn_mock(&[]);
    wait_ready(&base).await;
    let http = reqwest::Client::new();
    let id = create_session_with(&base, &http, json!({ "title": "clear probe" })).await;
    let resp = post_outcome(&http, &base, &id, json!({ "form": "idle_failed", "ms": 0 })).await;
    assert_eq!(resp.status().as_u16(), 200, "форма idle_failed принята");
    let terminal = get_tail(&http, &base, &id).await;
    assert!(
        head_id(&terminal).starts_with("msg_term_idle_"),
        "терминальный хвост выставлен: {terminal}"
    );
    let resp = post_outcome(&http, &base, &id, json!({ "clear": true })).await;
    assert_eq!(resp.status().as_u16(), 200, "clear принят");
    let cleared: Value = resp.json().await.expect("json clear");
    assert_eq!(cleared["data"]["cleared"], true, "ответ clear: {cleared}");
    let tail = get_tail(&http, &base, &id).await;
    assert!(
        head_id(&tail).starts_with("msg_idle_"),
        "после clear хвост обычный idle: {tail}"
    );
    assert!(
        !tail["data"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .any(|m| m["id"]
                .as_str()
                .unwrap_or_default()
                .starts_with("msg_term_")),
        "после clear терминальных записей в хвосте нет: {tail}"
    );
}

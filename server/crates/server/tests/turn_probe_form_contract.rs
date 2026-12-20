//! Оси терминального хвоста исполнителя (#2793): ручка мока
//! `POST /api/session/{id}/turn-outcome` и сверка с осями пина
//! `message_tail.idle_failed_axes` / `assistant_error_axes`.
//! Формы сняты живой пробой opencode 2.6.4 20.12.2026 (ранбук «Проба
//! формы executor-API»): idle при failed несёт outcome и error; ассистент
//! при finish:error — finish и error. Дрейф осей у исполнителя иначе
//! молчит: проба хода читает `error: None` и паркует как до фикса.

mod common;

use common::form::{Diff, Pin};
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

async fn set_terminal(http: &reqwest::Client, base: &str, id: &str, body: Value) {
    let resp = http
        .post(format!("{base}/api/session/{id}/turn-outcome"))
        .json(&body)
        .send()
        .await
        .expect("turn-outcome handle");
    assert!(
        resp.status().is_success(),
        "ручка turn-outcome отказала: {}",
        resp.status()
    );
}

fn present_axes(msg: &Value, axes: &[String]) -> Vec<String> {
    axes.iter()
        .filter(|a| msg.get(a.as_str()).is_some_and(|v| !v.is_null()))
        .cloned()
        .collect()
}

#[tokio::test]
async fn terminal_idle_failed_tail_matches_pin_axes() {
    let (base, _mock) = spawn_mock(&[]);
    wait_ready(&base).await;
    let http = reqwest::Client::new();
    let pin = Pin::load();
    let id = create_session_with(&base, &http, json!({ "title": "terminal probe" })).await;
    set_terminal(&http, &base, &id, json!({ "form": "idle_failed", "ms": 0 })).await;
    let tail = get_tail(&http, &base, &id).await;
    let data = tail["data"].as_array().cloned().unwrap_or_default();
    let mut d = Diff::default();
    let head = data.first().cloned().unwrap_or_default();
    d.expect(
        "message_tail.idle_failed.type",
        head["type"] == "idle",
        "голова терминального хвоста не idle-запись",
    );
    d.expect(
        "message_tail.idle_failed.outcome",
        head["outcome"] == "failed",
        "idle-запись при failed не несёт outcome=failed",
    );
    d.field_set(
        "message_tail.idle_failed_axes",
        &pin.idle_failed_axes,
        &present_axes(&head, &pin.idle_failed_axes),
    );
    d.expect(
        "message_tail.idle_failed.error",
        head["error"].is_object() && head["error"]["type"].is_string(),
        "idle-запись при failed без объекта error.type",
    );
    d.finish("терминальный idle failed");
}

#[tokio::test]
async fn terminal_assistant_aborted_tail_matches_pin_axes() {
    let (base, _mock) = spawn_mock(&[]);
    wait_ready(&base).await;
    let http = reqwest::Client::new();
    let pin = Pin::load();
    let id = create_session_with(&base, &http, json!({ "title": "terminal probe" })).await;
    set_terminal(
        &http,
        &base,
        &id,
        json!({ "form": "assistant_aborted", "ms": 0 }),
    )
    .await;
    let tail = get_tail(&http, &base, &id).await;
    let data = tail["data"].as_array().cloned().unwrap_or_default();
    let mut d = Diff::default();
    d.expect(
        "message_tail.assistant_error.idle_interrupted",
        data.first()
            .map(|m| m["type"] == "idle" && m["outcome"] == "interrupted")
            .unwrap_or(false),
        "голова interrupt-хвоста не idle{outcome:interrupted}",
    );
    let assistant = data.iter().find(|m| m["type"] == "assistant").cloned();
    let msg = assistant.unwrap_or_default();
    d.expect(
        "message_tail.assistant_error.finish",
        msg["finish"] == "error",
        "ассистент сбоя не несёт finish=error",
    );
    d.field_set(
        "message_tail.assistant_error_axes",
        &pin.assistant_error_axes,
        &present_axes(&msg, &pin.assistant_error_axes),
    );
    d.expect(
        "message_tail.assistant_error.error",
        msg["error"].is_object() && msg["error"]["type"] == "aborted",
        "ассистент сбоя без error{type:aborted}",
    );
    d.finish("терминальный assistant aborted");
}

//! Пин #2507 (tester): после DELETE значение не отдаётся reveal,
//! а список пуст — регрессия «delete не снёс значение» светилась бы
//! явным reveal. Отдельный файл: `ui_secrets_tests.rs` у канона 200.

use crate::api::test_support::{secrets_call, secrets_call_ok, secrets_stand, secrets_usecase};
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn reveal_after_delete_is_404_and_list_empty() {
    let app = secrets_stand(secrets_usecase());
    secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": "значение-ловушка-2507", "description": "Токен стенда" })),
    )
    .await;
    let deleted = secrets_call_ok(
        &app,
        "DELETE",
        "/api/projects/uwuwu/secrets/api_token",
        None,
    )
    .await;
    assert_eq!(deleted["deleted"], true);
    let (st, _, _) = secrets_call(
        &app,
        "GET",
        "/api/projects/uwuwu/secrets/api_token/reveal",
        None,
        true,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "reveal после удаления");
    let list = secrets_call_ok(&app, "GET", "/api/projects/uwuwu/secrets", None).await;
    assert_eq!(
        list["secrets"].as_array().map(|a| a.len()),
        Some(0),
        "список пуст после удаления: {list}"
    );
}

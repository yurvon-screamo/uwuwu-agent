//! Пины REST-контура секретов (#2507 срез 2): гейт, кодировки PUT,
//! список без значений, reveal с no-store, round-trip ключа.
//! Стенд и вызов — `test_support` (канон размера файла, #2333).

use crate::api::test_support::{secrets_call, secrets_call_ok, secrets_stand, secrets_usecase};
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::SecretsUseCase;

const TRAP: &str = "значение-ловушка-2507";

#[tokio::test]
async fn gate_covers_all_routes() {
    let app = secrets_stand(secrets_usecase());
    for (method, uri, body) in [
        ("GET", "/api/projects/uwuwu/secrets", None),
        (
            "PUT",
            "/api/projects/uwuwu/secrets/k",
            Some(json!({ "value": "x" })),
        ),
        ("DELETE", "/api/projects/uwuwu/secrets/k", None),
        ("GET", "/api/projects/uwuwu/secrets/k/reveal", None),
    ] {
        let (st, _, _) = secrets_call(&app, method, uri, body, false).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
}

#[tokio::test]
async fn crud_partial_put_and_reveal() {
    let app = secrets_stand(secrets_usecase());
    let created = secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": TRAP, "description": "Токен стенда" })),
    )
    .await;
    assert_eq!(created["existed"], false);
    assert_eq!(created["description"], "Токен стенда");
    assert!(
        !created.to_string().contains(TRAP),
        "эхо значения: {created}"
    );

    let list = secrets_call_ok(&app, "GET", "/api/projects/uwuwu/secrets", None).await;
    assert_eq!(list["secrets"][0]["key"], "api_token");
    assert_eq!(list["secrets"][0]["description"], "Токен стенда");
    assert!(
        !list.to_string().contains(TRAP),
        "значение в списке: {list}"
    );

    // Только описание: значение сохранено.
    secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "description": "Новое описание" })),
    )
    .await;
    let (_, _, revealed) = secrets_call(
        &app,
        "GET",
        "/api/projects/uwuwu/secrets/api_token/reveal",
        None,
        true,
    )
    .await;
    assert_eq!(revealed["value"], TRAP);

    // Только значение: описание сохранено; null-поля — «не трогать».
    let again = secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": "второе", "description": null })),
    )
    .await;
    assert_eq!(again["description"], "Новое описание");
    secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": null, "description": null })),
    )
    .await;

    // Пустое описание очищает; пустое значение — 400.
    let cleared = secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "description": "" })),
    )
    .await;
    assert_eq!(cleared["description"], Value::Null);
    let (st, _, _) = secrets_call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": "" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Без значения на отсутствующий ключ — 404.
    let (st, _, _) = secrets_call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/absent_key",
        Some(json!({ "description": "d" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn reveal_headers_and_absent_cases() {
    let app = secrets_stand(secrets_usecase());
    secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/k",
        Some(json!({ "value": TRAP })),
    )
    .await;
    let (st, headers, v) = secrets_call(
        &app,
        "GET",
        "/api/projects/uwuwu/secrets/k/reveal",
        None,
        true,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(v["value"], TRAP);

    for (method, uri, body) in [
        ("GET", "/api/projects/uwuwu/secrets/nope/reveal", None),
        ("DELETE", "/api/projects/uwuwu/secrets/nope", None),
        ("GET", "/api/projects/unknown/secrets", None),
    ] {
        let (st, _, _) = secrets_call(&app, method, uri, body, true).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{method} {uri}");
    }
    let (st, _, _) = secrets_call(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/a%3Ab",
        Some(json!({ "value": "x" })),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "двоеточие в ключе");
}

/// После DELETE значение больше не отдаётся reveal, а список пуст:
/// регрессия «delete не снёс значение» светилась бы явным reveal.
#[tokio::test]
async fn reveal_after_delete_is_404_and_list_empty() {
    let app = secrets_stand(secrets_usecase());
    secrets_call_ok(
        &app,
        "PUT",
        "/api/projects/uwuwu/secrets/api_token",
        Some(json!({ "value": TRAP, "description": "Токен стенда" })),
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

#[tokio::test]
async fn missing_and_broken_backends_are_503() {
    for uc in [
        SecretsUseCase::missing(vec!["uwuwu".into()]),
        SecretsUseCase::broken("redb open: битый".into(), vec!["uwuwu".into()]),
    ] {
        let app = secrets_stand(Arc::new(uc));
        let (st, _, v) = secrets_call(&app, "GET", "/api/projects/uwuwu/secrets", None, true).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    }
}

/// Ключ в пути percent-encoded (#2507 Low): кириллица ходит round-trip.
#[tokio::test]
async fn cyrillic_key_round_trip() {
    let app = secrets_stand(secrets_usecase());
    let enc = "%D0%BF%D0%B0%D1%80%D0%BE%D0%BB%D1%8C-%D1%81%D1%82%D0%B5%D0%BD%D0%B4%D0%B0";
    let uri = format!("/api/projects/uwuwu/secrets/{enc}");
    secrets_call_ok(
        &app,
        "PUT",
        &uri,
        Some(json!({ "value": TRAP, "description": "стенд" })),
    )
    .await;
    let list = secrets_call_ok(&app, "GET", "/api/projects/uwuwu/secrets", None).await;
    assert_eq!(list["secrets"][0]["key"], "пароль-стенда");
    let (_, _, revealed) = secrets_call(&app, "GET", &format!("{uri}/reveal"), None, true).await;
    assert_eq!(revealed["value"], TRAP);
    let deleted = secrets_call_ok(&app, "DELETE", &uri, None).await;
    assert_eq!(deleted["deleted"], true);
    let (st, _, _) = secrets_call(&app, "DELETE", &uri, None, true).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

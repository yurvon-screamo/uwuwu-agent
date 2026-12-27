//! Тесты контура управления подключениями (#2375): гейт, список
//! без секретов, регистрация политикой, удаление, ветка капа.

use super::*;
use crate::api::oauth::support::FakeClock;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use tower::ServiceExt;

/// Контур управления на тестовом сторе (#2375): гейт, список
/// без секретов, регистрация политикой, удаление из реестра.
/// Поднимается через тот же `build_oauth`, что и боевой контур.
async fn stand(state_file: &std::path::Path) -> (Router, Arc<AppState>) {
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(FakeClock::new(1_000));
    let cfg = crate::config::OauthCfg {
        issuer: "http://127.0.0.1:8099".into(),
        resource: "http://127.0.0.1:8099/mcp".into(),
        password_env: "TEST_OAUTH_PW".into(),
        scopes: vec!["mcp:tools".into()],
        register_limit: 1000,
        register_window_min: 15,
        login_limit: 10,
        login_window_min: 15,
        client_ttl_days: 30,
        factory_actor_refs: vec![],
    };
    let (oauth_routes, _gate, server) =
        super::super::super::oauth::build_oauth(&cfg, "pw", clock.clone(), state_file)
            .await
            .expect("oauth stand");
    let state = Arc::new(AppState {
        mode: "observe",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(10, 15 * 60_000, clock)),
        ui: None,
        attachments: None,
        oauth: Some(server),
        analys_queue: None,
    });
    let app = crate::api::http::router(state.clone()).merge(oauth_routes);
    (app, state)
}

fn req(method: &str, uri: &str, cookie: bool, body: Option<&str>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if cookie {
        b = b.header("cookie", "oc_gate=test-hash");
    }
    if body.is_some() {
        b = b.header("content-type", "application/json");
    }
    b.body(Body::from(body.unwrap_or("").to_string())).unwrap()
}

async fn body_json(res: axum::response::Response) -> (StatusCode, serde_json::Value) {
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, v)
}

#[tokio::test]
async fn admin_gate_list_register_delete() {
    let holder = crate::api::oauth::support::test_dir("admin-2375");
    let (app, _state) = stand(&holder.path().join("state.json")).await;

    // Без куки — 401 на всех трёх маршрутах.
    for (m, u, b) in [
        ("GET", "/api/oauth-clients", None),
        (
            "POST",
            "/api/oauth-clients",
            Some(r#"{"redirect_uris":["https://example.com/cb"]}"#),
        ),
        ("DELETE", "/api/oauth-clients/unknown", None),
    ] {
        let res = app.clone().oneshot(req(m, u, false, b)).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{m} {u}");
    }

    // С кукой: пустой список.
    let res = app
        .clone()
        .oneshot(req("GET", "/api/oauth-clients", true, None))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["clients"].as_array().unwrap().len(), 0);

    // Пустой список URI — 400 до политики.
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"redirect_uris":["  ",""]}"#),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // Запрещённая схема — отказ политики человеческим текстом, не 401.
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"redirect_uris":["myapp://evil/cb"]}"#),
        ))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["error"].as_str().unwrap().contains("политику"), "{v}");

    // Успешная регистрация: секрет один раз в ответе.
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"name":"Тест","redirect_uris":["https://example.com/cb"]}"#),
        ))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let client_id = v["client_id"].as_str().unwrap().to_string();
    assert!(
        v["client_secret"].as_str().is_some_and(|s| !s.is_empty()),
        "{v}"
    );

    // Список без секретов и хешей; дата и скоупы на месте.
    let res = app
        .clone()
        .oneshot(req("GET", "/api/oauth-clients", true, None))
        .await
        .unwrap();
    let (_, v) = body_json(res).await;
    let text = v.to_string();
    assert!(!text.contains("client_secret"), "{v}");
    assert!(!text.contains("secret_hash"), "{v}");
    let row = &v["clients"][0];
    assert_eq!(row["client_id"], client_id);
    assert_eq!(row["name"], "Тест");
    assert!(row["updated_ms"].as_u64().is_some(), "{row}");
    assert!(
        !row["allowed_scopes"].as_array().unwrap().is_empty()
            || !row["default_scopes"].as_array().unwrap().is_empty(),
        "{row}"
    );

    // Удаление несуществующего — 404.
    let res = app
        .clone()
        .oneshot(req("DELETE", "/api/oauth-clients/nope", true, None))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Удаление настоящего: список пуст без рестарта.
    let res = app
        .clone()
        .oneshot(req(
            "DELETE",
            &format!("/api/oauth-clients/{client_id}"),
            true,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = app
        .clone()
        .oneshot(req("GET", "/api/oauth-clients", true, None))
        .await
        .unwrap();
    let (_, v) = body_json(res).await;
    assert_eq!(v["clients"].as_array().unwrap().len(), 0);
}

/// Гейт до тела (#2375 ревью): битый JSON без куки — 401 (не 422
/// экстрактора), с кукой — честный 400.
#[tokio::test]
async fn admin_bad_json_gate_before_body() {
    let holder = crate::api::oauth::support::test_dir("admin-badjson-2375");
    let (app, _state) = stand(&holder.path().join("state.json")).await;
    let res = app
        .clone()
        .oneshot(req("POST", "/api/oauth-clients", false, Some("{not json")))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = app
        .clone()
        .oneshot(req("POST", "/api/oauth-clients", true, Some("{not json")))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

/// Ветка капа (#2375): пре-чек длины списка до регистрации
/// даёт 409 с человеческим текстом, а не 500 и не 401.
#[tokio::test]
async fn admin_cap_is_conflict() {
    let holder = crate::api::oauth::support::test_dir("admin-cap-2375");
    let (app, state) = stand(&holder.path().join("state.json")).await;
    let server = state.oauth.clone().expect("oauth server");
    // Реестр до капа — напрямую через стор (мимо DCR-троттлинга).
    for i in 0..OAUTH_CLIENT_CAP {
        let client = oauth_as::Client {
            client_id: oauth_as::ClientId::new(format!("cap-filler-{i}")),
            auth: oauth_as::ClientAuth::Public,
            grant_types: vec![oauth_as::GrantType::AuthorizationCode],
            redirect_uris: vec!["http://127.0.0.1:8099/cb".into()],
            allowed_scopes: oauth_as::ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
            default_scopes: oauth_as::ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
            name: None,
            registration: None,
        };
        oauth_as::Storage::put_client(server.store(), client)
            .await
            .expect("put filler");
    }
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"redirect_uris":["https://example.com/cb"]}"#),
        ))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert!(v["error"].as_str().unwrap().contains("предел"), "{v}");
    // Матч текста ошибки стора — второй механизм той же ветки.
    assert!(is_cap_error(&oauth_as::StorageError::new(
        "oauth client cap reached"
    )));
    assert!(!is_cap_error(&oauth_as::StorageError::new("disk full")));
    assert!(
        !is_cap_error(&oauth_as::StorageError::new("cap exceeded elsewhere")),
        "подстрока cap — ещё не кап (ревью #2375)"
    );
}

/// Скоупы вне потолка конфига (#2375, таблица С1): отказ —
/// 400 человеческим текстом, а не 401/500, и запись в реестре
/// не создаётся. Сценарий «отказы регистрации различимы» из
/// тела задачи, которого у разработчика не было.
#[tokio::test]
async fn admin_scope_above_ceiling_is_human_400() {
    let holder = crate::api::oauth::support::test_dir("admin-scopes-2375");
    let (app, _state) = stand(&holder.path().join("state.json")).await;
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"redirect_uris":["https://example.com/cb"],"scopes":"admin:super"}"#),
        ))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let text = v["error"].as_str().expect("человеческий текст ошибки");
    // Текст именно ветки invalid_client_metadata (ревью тестов):
    // подмена её на текст политики обязана краснить этот тест —
    // три текста отказов различимы, а не «непустой и без 401».
    assert!(
        text.contains("Недопустимые параметры подключения"),
        "текст ветки метаданных: {v}"
    );
    assert!(
        !text.contains("политику сервера"),
        "отказ скоупов не маскируется под политику URI: {v}"
    );
    // Реестр не изменился: запись не создана.
    let res = app
        .clone()
        .oneshot(req("GET", "/api/oauth-clients", true, None))
        .await
        .unwrap();
    let (_, v) = body_json(res).await;
    assert_eq!(v["clients"].as_array().unwrap().len(), 0, "{v}");
}

/// Контур без секции oauth (поле None, #2375 С1): за кукой гейта
/// все три маршрута отвечают 404 «oauth unavailable», а без куки
/// по-прежнему 401 — гейт старше недоступности.
#[tokio::test]
async fn admin_oauth_unavailable_is_404_behind_gate() {
    let clock: Arc<dyn uwuwu_usecase::Clock> =
        Arc::new(crate::api::oauth::support::FakeClock::new(1_000));
    let state = Arc::new(AppState {
        mode: "observe",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(10, 15 * 60_000, clock)),
        ui: None,
        attachments: None,
        oauth: None,
        analys_queue: None,
    });
    let app = crate::api::http::router(state);
    for (m, u, b, cookie, want) in [
        (
            "GET",
            "/api/oauth-clients",
            None,
            true,
            StatusCode::NOT_FOUND,
        ),
        (
            "POST",
            "/api/oauth-clients",
            Some(r#"{"redirect_uris":["https://example.com/cb"]}"#),
            true,
            StatusCode::NOT_FOUND,
        ),
        (
            "DELETE",
            "/api/oauth-clients/whatever",
            None,
            true,
            StatusCode::NOT_FOUND,
        ),
        (
            "GET",
            "/api/oauth-clients",
            None,
            false,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "POST",
            "/api/oauth-clients",
            Some(r#"{"redirect_uris":["https://example.com/cb"]}"#),
            false,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "DELETE",
            "/api/oauth-clients/whatever",
            None,
            false,
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let res = app.clone().oneshot(req(m, u, cookie, b)).await.unwrap();
        assert_eq!(res.status(), want, "{m} {u} cookie={cookie}");
    }
}

/// #2531 S5: PATCH паузы/имени/scope — тем же гейтом; пауза видна и
/// в DTO списка, и протоколу (get_client → None); чужие ключи тела
/// (client_id/секрет) — 400; несуществующий клиент — 404.
#[tokio::test]
async fn admin_patch_pause_name_scopes() {
    use oauth_as::Storage;
    let holder = crate::api::oauth::support::test_dir("admin-patch-2531");
    let (app, state) = stand(&holder.path().join("state.json")).await;
    let res = app
        .clone()
        .oneshot(req(
            "POST",
            "/api/oauth-clients",
            true,
            Some(r#"{"name":"Тест","redirect_uris":["https://example.com/cb"]}"#),
        ))
        .await
        .unwrap();
    let (_, v) = body_json(res).await;
    let client_id = v["client_id"].as_str().unwrap().to_string();
    let uri = format!("/api/oauth-clients/{client_id}");

    // Без куки — 401 до тела.
    let res = app
        .clone()
        .oneshot(req("PATCH", &uri, false, Some(r#"{"paused":true}"#)))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // Чужие ключи — 400.
    for bad in [
        r#"{"client_id":"other"}"#,
        r#"{"client_secret":"x"}"#,
        r#"{"redirect_uris":["https://evil.example/cb"]}"#,
        r#"{}"#,
        r#"{"name":"  "}"#,
        r#"{"scopes":[]}"#,
    ] {
        let res = app
            .clone()
            .oneshot(req("PATCH", &uri, true, Some(bad)))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    // Несуществующий клиент — 404.
    let res = app
        .clone()
        .oneshot(req(
            "PATCH",
            "/api/oauth-clients/nope",
            true,
            Some(r#"{"paused":true}"#),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Пауза + переименование + scope одним PATCH.
    let res = app
        .clone()
        .oneshot(req(
            "PATCH",
            &uri,
            true,
            Some(r#"{"paused":true,"name":"На паузе","scopes":["mcp:tools"]}"#),
        ))
        .await
        .unwrap();
    let (status, v) = body_json(res).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["paused"], true, "{v}");
    assert_eq!(v["name"], "На паузе", "{v}");

    // Протокол паузу видит: get_client пуст, хотя строка в реестре есть.
    let server = state.oauth.clone().expect("oauth");
    let cid = oauth_as::ClientId::new(&client_id);
    assert!(
        server.store().get_client(&cid).await.unwrap().is_none(),
        "paused-клиент не виден протоколу"
    );
    let rows = server.store().list_clients().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].paused);

    // Снятие паузы возвращает клиента протоколу.
    let res = app
        .clone()
        .oneshot(req("PATCH", &uri, true, Some(r#"{"paused":false}"#)))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        server.store().get_client(&cid).await.unwrap().is_some(),
        "снятая пауза возвращает клиента"
    );
}

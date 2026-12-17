//! Сквозной флоу и гейт /mcp (#1814): всё по проводу.

use super::support::{
    authorize_and_token, full_token, get, json, post, register, stand, stand_with_limits,
    StatusCode,
};
use oauth_as::{Client, ClientAuth, GrantType, ScopeSet, Storage};

#[tokio::test]
async fn protected_resource_metadata_on_both_paths() {
    let (router, _, _, _dir) = stand().await;
    for uri in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let (status, _, bytes) = get(&router, uri, vec![]).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        let doc: serde_json::Value = json(&bytes);
        assert_eq!(doc["resource"], "http://127.0.0.1:8099/mcp");
        assert_eq!(
            doc["authorization_servers"],
            serde_json::json!(["http://127.0.0.1:8099"])
        );
    }
}

#[tokio::test]
async fn authorization_server_metadata_has_no_device_members() {
    let (router, _, _, _dir) = stand().await;
    let (status, _, bytes) = get(&router, "/.well-known/oauth-authorization-server", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let doc: serde_json::Value = json(&bytes);
    assert!(doc.get("device_authorization_endpoint").is_none());
    assert_eq!(
        doc["grant_types_supported"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert!(doc.get("registration_endpoint").is_some());
    assert_eq!(
        doc["authorization_endpoint"],
        serde_json::json!("http://127.0.0.1:8099/authorize"),
        "рекламируемый authorization_endpoint — живой путь этого же AS, не чужой"
    );
    let methods = doc["code_challenge_methods_supported"]
        .as_array()
        .expect("pkce methods")
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>();
    assert!(methods.contains(&"S256"));
    let auth_methods = doc["token_endpoint_auth_methods_supported"]
        .as_array()
        .expect("auth methods")
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>();
    for m in ["none", "client_secret_basic", "client_secret_post"] {
        assert!(auth_methods.contains(&m), "{m}");
    }
}

async fn tools_list(mcp: &axum::Router, token: &str) -> (StatusCode, String) {
    let (status, _, bytes) = post(
        mcp,
        "/mcp",
        vec![
            ("content-type", "application/json".to_string()),
            ("authorization", format!("Bearer {token}")),
        ],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
    )
    .await;
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn oauth_token_reaches_tools_list() {
    let (router, gate, _, _dir) = stand().await;
    let issued = full_token(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let mcp = mcp_app(Some(gate));
    let (status, body) = tools_list(&mcp, &issued.access).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"tools\""), "{body}");
}

#[tokio::test]
async fn registration_without_scope_yields_working_token() {
    // DCR без scope → authorize без scope → токен со скоупом из конфига
    // (заполнение в файловом put_client: иначе «мёртвая» регистрация).
    let (router, gate, _, _dir) = stand().await;
    let issued = full_token(&router, "http://127.0.0.1:8099/cb", None).await;
    let mcp = mcp_app(Some(gate));
    let (status, body) = tools_list(&mcp, &issued.access).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn mcp_without_token_challenges_with_metadata() {
    let (_router, gate, _, _dir) = stand().await;
    let mcp = mcp_app(Some(gate));
    let (status, headers, _) = post(
        &mcp,
        "/mcp",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let challenge = headers
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(challenge.contains("resource_metadata="), "{challenge}");
    assert!(challenge.contains("scope=\"mcp:tools\""), "{challenge}");
}

#[tokio::test]
async fn custom_scope_token_gets_403_insufficient_scope() {
    let (router, gate, _, _dir) = stand().await;
    // Регистрация напрямую в стор: DCR с таким scope потолок бы отказал.
    let client = Client {
        client_id: oauth_as::ClientId::new("custom-scope-client"),
        auth: ClientAuth::Public,
        grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
        redirect_uris: vec!["http://127.0.0.1:8099/cb".to_string()],
        allowed_scopes: ScopeSet::from_tokens(["other"]).expect("scope"),
        default_scopes: ScopeSet::from_tokens(["other"]).expect("scope"),
        name: None,
        registration: None,
    };
    gate.auth_server()
        .store()
        .put_client(client)
        .await
        .expect("seed custom client");
    let issued = authorize_and_token(
        &router,
        "custom-scope-client",
        "http://127.0.0.1:8099/cb",
        Some("other"),
    )
    .await;
    let mcp = mcp_app(Some(gate));
    let (status, headers, _) = post(
        &mcp,
        "/mcp",
        vec![
            ("content-type", "application/json".to_string()),
            ("authorization", format!("Bearer {}", issued.access)),
        ],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let challenge = headers
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(challenge.contains("insufficient_scope"), "{challenge}");
}

#[tokio::test]
async fn wrong_password_is_401() {
    let (router, _, _, _dir) = stand().await;
    let (status, headers, _) = get(&router, "/oauth/login?next=/", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
    let nonce_value = super::support::nonce_value(&nonce);
    let form = format!("password=wrong&nonce={nonce_value}&next=/");
    let (status, _, _) = post(
        &router,
        "/oauth/login",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", nonce),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_limiter_answers_429() {
    let (router, _, _, _dir) = stand_with_limits(1000, 2).await;
    let bad_login = || async {
        let (status, headers, _) = get(&router, "/oauth/login?next=/", vec![]).await;
        assert_eq!(status, StatusCode::OK);
        let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
        let nonce_value = super::support::nonce_value(&nonce);
        let form = format!("password=wrong&nonce={nonce_value}&next=/");
        post(
            &router,
            "/oauth/login",
            vec![
                (
                    "content-type",
                    "application/x-www-form-urlencoded".to_string(),
                ),
                ("cookie", nonce),
                ("x-real-ip", "10.8.8.8".to_string()),
            ],
            axum::body::Body::from(form),
        )
        .await
    };
    for _ in 0..2 {
        let (status, _, _) = bad_login().await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, headers, _) = bad_login().await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(axum::http::header::RETRY_AFTER));
}

#[tokio::test]
async fn refresh_rotates_and_reuse_fails() {
    let (router, _, _, _dir) = stand().await;
    let issued = full_token(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let refresh = issued.refresh.expect("refresh issued");
    let form = |token: &str| {
        format!(
            "grant_type=refresh_token&refresh_token={}&client_id={}",
            token, issued.client_id
        )
    };
    let (status, _, bytes) = post(
        &router,
        "/token",
        vec![(
            "content-type",
            "application/x-www-form-urlencoded".to_string(),
        )],
        axum::body::Body::from(form(&refresh)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    // Повторное использование того же refresh — отказ (детект reuse).
    let (status, _, _) = post(
        &router,
        "/token",
        vec![(
            "content-type",
            "application/x-www-form-urlencoded".to_string(),
        )],
        axum::body::Body::from(form(&refresh)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn mcp_app(gate: Option<std::sync::Arc<super::OauthGate>>) -> axum::Router {
    use crate::api::test_support::{blob_usecase, tool_hub, StubCronState, StubWiki};
    let (tools, _) = tool_hub(
        std::sync::Arc::new(StubWiki),
        blob_usecase(),
        std::sync::Arc::new(StubCronState::default()),
    );
    let state = std::sync::Arc::new(crate::api::McpState { tools, oauth: gate });
    crate::api::mcp_router(state)
}

/// Страницы логина не кэшируются и не фреймятся (defense-in-depth).
#[tokio::test]
async fn login_pages_carry_no_store_headers() {
    let (router, _, _, _dir) = stand().await;
    let (status, headers, _) = get(&router, "/oauth/login?next=/", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    for (name, want) in [
        ("content-type", "text/html; charset=utf-8"),
        ("cache-control", "no-store"),
        ("x-frame-options", "DENY"),
    ] {
        assert_eq!(
            headers.get(name).and_then(|v| v.to_str().ok()),
            Some(want),
            "{name}"
        );
    }
}

/// Без секции [oauth] гейт выключен — fail-closed 401 на любой токен,
/// включая бывший статичный bearer (#2318: тихого обхода нет).
#[tokio::test]
async fn oauth_disabled_is_fail_closed() {
    let mcp = mcp_app(None);
    for token in ["", "Bearer wrong"] {
        let mut headers = vec![("content-type", "application/json".to_string())];
        if !token.is_empty() {
            headers.push(("authorization", token.to_string()));
        }
        let (status, headers, bytes) = post(
            &mcp,
            "/mcp",
            headers,
            axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "токен: {token:?}");
        assert!(
            headers.get("www-authenticate").is_none(),
            "без OAuth нет challenge"
        );
        assert!(String::from_utf8_lossy(&bytes).contains("unauthorized"));
    }
}

/// Анонимный /authorize: логин → возврат на исходный URL → consent.
/// Проверяет всю цепочку, а не только первый 303: GET без сессии,
/// форма логина, POST с настоящим next, GET исходного URL с сессией,
/// страница согласия с именем клиента.
#[tokio::test]
async fn anonymous_authorize_returns_after_login() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let (target, _) =
        super::support::authorize_url(&client_id, "http://127.0.0.1:8099/cb", Some("mcp:tools"));
    let (status, headers, _) = get(&router, &target, vec![]).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "аноним → логин");
    let login_url = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        login_url.starts_with("/oauth/login?next=/authorize%3F"),
        "{login_url}"
    );
    // Форма логина по редиректу: скрытые next/nonce берём из тела формы,
    // а не из URL — иначе сломанный рендер (next="/") тест не ловит.
    let (status, headers, body) = get(&router, login_url, vec![]).await;
    assert_eq!(status, StatusCode::OK, "форма логина");
    let page = String::from_utf8_lossy(&body).into_owned();
    let next = super::support::extract_input(&page, "next").expect("hidden next");
    assert_eq!(next, target, "форма ведёт ровно на исходный /authorize");
    let nonce_field = super::support::extract_input(&page, "nonce").expect("hidden nonce");
    let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
    assert_eq!(
        nonce_field,
        super::support::nonce_value(&nonce),
        "форма несёт свежий nonce"
    );
    let form = format!(
        "password=pw&nonce={}&next={}",
        super::support::enc(&nonce_field),
        super::support::enc(&next)
    );
    let (status, headers, _) = post(
        &router,
        "/oauth/login",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", nonce),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "логин → возврат");
    let back = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("возврат на исходный URL");
    assert_eq!(back, target, "возврат ровно на исходный /authorize");
    // С сессией — страница согласия с именем клиента, а не редирект.
    let session =
        super::support::set_cookie(&headers, "uwuwu_oauth_session").expect("session cookie");
    let (status, _, body) = get(&router, back, vec![("cookie", session)]).await;
    assert_eq!(status, StatusCode::OK, "страница согласия");
    let page = String::from_utf8_lossy(&body);
    assert!(page.contains(&client_id), "согласие называет клиента");
}
/// Статичный bearer отклоняется и при включённом OAuth (#2318):
/// единственный путь — OAuth-токен, статичный секрет не принимается.
#[tokio::test]
async fn static_bearer_is_rejected_with_oauth_on() {
    let (_router, gate, _, _dir) = stand().await;
    let mcp = mcp_app(Some(gate));
    let (status, headers, _) = post(
        &mcp,
        "/mcp",
        vec![
            ("content-type", "application/json".to_string()),
            ("authorization", "Bearer test-bearer".to_string()),
        ],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "статичный bearer — 401");
    let challenge = headers
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(challenge.contains("resource_metadata="), "{challenge}");
}

/// Чужой bearer при включённом OAuth — 401 с challenge.
#[tokio::test]
async fn foreign_bearer_is_unauthorized_with_challenge() {
    let (_router, gate, _, _dir) = stand().await;
    let mcp = mcp_app(Some(gate));
    let (status, headers, _) = post(
        &mcp,
        "/mcp",
        vec![
            ("content-type", "application/json".to_string()),
            ("authorization", "Bearer wrong".to_string()),
        ],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let challenge = headers
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(challenge.contains("resource_metadata="), "{challenge}");
}

/// Чужой скоуп в /authorize — invalid_scope (валидация адаптера).
#[tokio::test]
async fn authorize_with_foreign_scope_is_invalid_scope() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let (cookies, _, _) = super::support::login_consent_page(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let challenge = super::support::pkce_pair().1;
    let url = format!(
        "/authorize?response_type=code&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8099%2Fcb&scope=other&code_challenge={challenge}&code_challenge_method=S256&resource=http%3A%2F%2F127.0.0.1%3A8099%2Fmcp"
    );
    let (status, headers, _) = get(&router, &url, vec![("cookie", cookies)]).await;
    assert_eq!(
        status,
        StatusCode::FOUND,
        "invalid_scope — редирект с ошибкой"
    );
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(location.contains("invalid_scope"), "{location}");
}

/// Неверный redirect_uri — отказ, а не код чужому адресу.
#[tokio::test]
async fn authorize_with_wrong_redirect_is_rejected() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let g = super::support::grant_code(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let url = format!(
        "/authorize?response_type=code&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8099%2Fevil&code_challenge={}&code_challenge_method=S256&resource=http%3A%2F%2F127.0.0.1%3A8099%2Fmcp&scope=mcp%3Atools",
        super::support::pkce_pair().1
    );
    let (status, _, _) = get(&router, &url, vec![("cookie", g.cookies)]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "чужой redirect");
}

/// Чужой resource — отказ (токены привязаны к ресурсу, RFC 8707).
#[tokio::test]
async fn authorize_with_wrong_resource_is_rejected() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let g = super::support::grant_code(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let url = format!(
        "/authorize?response_type=code&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8099%2Fcb&code_challenge={}&code_challenge_method=S256&resource=https%3A%2F%2Fother.example%2Fmcp&scope=mcp%3Atools",
        super::support::pkce_pair().1
    );
    let (status, headers, _) = get(&router, &url, vec![("cookie", g.cookies)]).await;
    assert_eq!(
        status,
        StatusCode::FOUND,
        "чужой resource — редирект с ошибкой"
    );
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(location.contains("invalid_target"), "{location}");
}

/// Неверный verifier — invalid_grant; код при этом НЕ сгорает:
/// библиотека сверяет verifier до изъятия, опечатка не убивает флоу.
#[tokio::test]
async fn token_with_wrong_verifier_is_invalid_grant() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", None).await;
    let g = super::support::grant_code(&router, &client_id, "http://127.0.0.1:8099/cb", None).await;
    let (status, bytes) = super::support::exchange_code(
        &router,
        &g.code,
        &client_id,
        "http://127.0.0.1:8099/cb",
        "wrong",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let tok: serde_json::Value = json(&bytes);
    assert_eq!(tok["error"], "invalid_grant");
    // Повтор того же кода с верным verifier — успех: код не сгорел.
    let (status, _) = super::support::exchange_code(
        &router,
        &g.code,
        &client_id,
        "http://127.0.0.1:8099/cb",
        &g.verifier,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "код жив после неверной попытки");
    // Третий обмен того же кода — код одноразовый.
    let (status, bytes) = super::support::exchange_code(
        &router,
        &g.code,
        &client_id,
        "http://127.0.0.1:8099/cb",
        &g.verifier,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "повтор кода");
    let tok: serde_json::Value = json(&bytes);
    assert_eq!(tok["error"], "invalid_grant");
}

/// Выметенный свипом клиент получает отказ в /authorize, а не код:
/// проверка идёт по поведению адаптера, а не по счётчику капа.
#[tokio::test]
async fn swept_client_is_rejected_at_authorize() {
    let (router, _, clock, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    // 31 день без активности + любая запись запускает свип (результат
    // не нужен — важен сам проход cap-проверки со свипом).
    clock.advance_ms(31 * 24 * 60 * 60 * 1000);
    let _ = register(&router, "http://127.0.0.1:8099/cb2", Some("mcp:tools")).await;
    // Тот же логин-флоу, но клиент выметен из файла и из памяти.
    let cookies = super::support::login_cookies(&router).await;
    let (authz, _verifier) =
        super::support::authorize_url(&client_id, "http://127.0.0.1:8099/cb", Some("mcp:tools"));
    let (status, headers, _) = get(&router, &authz, vec![("cookie", cookies)]).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "выметенный клиент: {status:?}"
    );
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(!location.contains("code="), "{location}");
}

/// Deny на согласии → access_denied клиенту (302 на его redirect_uri).
#[tokio::test]
async fn consent_deny_yields_access_denied() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let (cookies, csrf, authz) = super::support::login_consent_page(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let (status, headers, _) =
        super::support::post_consent(&router, &cookies, &csrf, &authz, "deny").await;
    assert_eq!(status, StatusCode::SEE_OTHER, "deny уходит");
    let back = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("deny redirect")
        .to_string();
    let (status, headers, _) = get(&router, &back, vec![("cookie", cookies)]).await;
    assert_eq!(status, StatusCode::FOUND, "access_denied клиенту");
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(location.contains("access_denied"), "{location}");
}

/// Чужой CSRF-токен — 403, форма не съедается молча.
#[tokio::test]
async fn consent_csrf_mismatch_is_rejected() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let (cookies, _csrf, authz) = super::support::login_consent_page(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let (status, _, _) =
        super::support::post_consent(&router, &cookies, "wrong", &authz, "allow").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "чужой csrf");
}

/// Повторная отправка той же формы — 403: one-shot уже съеден.
#[tokio::test]
async fn consent_form_reuse_is_rejected() {
    let (router, _, _, _dir) = stand().await;
    let client_id = register(&router, "http://127.0.0.1:8099/cb", Some("mcp:tools")).await;
    let (cookies, csrf, authz) = super::support::login_consent_page(
        &router,
        &client_id,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    let (status, _, _) =
        super::support::post_consent(&router, &cookies, &csrf, &authz, "allow").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, _, _) =
        super::support::post_consent(&router, &cookies, &csrf, &authz, "allow").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "повтор формы");
}

/// Залогиненный GET /oauth/login с чужим next — не редирект наружу.
#[tokio::test]
async fn login_form_ignores_foreign_next() {
    let (router, _, _, _dir) = stand().await;
    // Сначала логин: cookies сессии.
    let (status, headers, _) = get(&router, "/oauth/login?next=/", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
    let nonce_value = super::support::nonce_value(&nonce);
    let form = format!("password=pw&nonce={nonce_value}&next=/");
    let (status, headers, _) = post(
        &router,
        "/oauth/login",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", nonce),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let cookies = super::support::set_cookie(&headers, "uwuwu_oauth_session").expect("session");
    let (status, headers, _) = get(
        &router,
        "/oauth/login?next=https://evil.example/",
        vec![("cookie", cookies)],
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "защита от open redirect");
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(location, "/", "{location}");
}

/// Пустой пароль владельца — громкий отказ сборки, а не тихий off.
/// Пояс поверх `Config::secrets`: `build_oauth` не принимает пустой
/// секрет, даже если вызван напрямую, а не через конфиг.
#[tokio::test]
async fn empty_owner_password_is_loud_refusal() {
    use std::sync::Arc;
    let holder = super::support::test_dir("empty-pw");
    let dir = holder.path();
    let clock = Arc::new(super::support::FakeClock::new(1));
    let cfg = crate::config::OauthCfg {
        issuer: "http://127.0.0.1:8099".to_string(),
        resource: "http://127.0.0.1:8099/mcp".to_string(),
        password_env: "TEST_OAUTH_PW".to_string(),
        scopes: vec!["mcp:tools".to_string()],
        register_limit: 10,
        register_window_min: 15,
        login_limit: 10,
        login_window_min: 15,
        client_ttl_days: 30,
        factory_actor_refs: vec![],
    };
    let res = super::super::build_oauth(
        &cfg,
        "",
        clock as Arc<dyn uwuwu_usecase::Clock>,
        &dir.join("state.json"),
    )
    .await;
    assert!(res.is_err(), "пустой пароль — отказ старта");
}

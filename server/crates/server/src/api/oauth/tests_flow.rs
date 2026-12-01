//! Сквозной флоу и гейт /mcp (#1814): всё по проводу.

use super::support::{authorize_and_token, full_token, get, json, post, stand, stand_with_limits};
use oauth_as::{Client, ClientAuth, GrantType, ScopeSet, Storage};

#[tokio::test]
async fn protected_resource_metadata_on_both_paths() {
    let (router, _, _, _dir) = stand().await;
    for uri in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let (status, _, bytes) = get(&router, uri, vec![]).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{uri}");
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
    assert_eq!(status, axum::http::StatusCode::OK);
    let doc: serde_json::Value = json(&bytes);
    assert!(doc.get("device_authorization_endpoint").is_none());
    assert_eq!(
        doc["grant_types_supported"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert!(doc.get("registration_endpoint").is_some());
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

async fn tools_list(mcp: &axum::Router, token: &str) -> (axum::http::StatusCode, String) {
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
    let mcp = mcp_app(gate);
    let (status, body) = tools_list(&mcp, &issued.access).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert!(body.contains("\"tools\""), "{body}");
}

#[tokio::test]
async fn registration_without_scope_yields_working_token() {
    // Ключевой тест круга 4: DCR без scope → authorize без scope →
    // токен со скоупом из конфига, а не «мёртвая» регистрация.
    let (router, gate, _, _dir) = stand().await;
    let issued = full_token(&router, "http://127.0.0.1:8099/cb", None).await;
    let mcp = mcp_app(gate);
    let (status, body) = tools_list(&mcp, &issued.access).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
}

#[tokio::test]
async fn mcp_without_token_challenges_with_metadata() {
    let (router, gate, _, _dir) = stand().await;
    let mcp = mcp_app(gate);
    let _ = router;
    let (status, headers, _) = post(
        &mcp,
        "/mcp",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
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
    // DCR с таким scope потолок бы отказал — идём мимо регистрации.
    let issued = authorize_and_token(
        &router,
        "custom-scope-client",
        "http://127.0.0.1:8099/cb",
        Some("other"),
    )
    .await;
    let mcp = mcp_app(gate);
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
    assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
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
    assert_eq!(status, axum::http::StatusCode::OK);
    let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
    let nonce_value = nonce.split_once('=').map(|(_, v)| v).unwrap_or("");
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
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_limiter_answers_429() {
    let (router, _, _, _dir) = stand_with_limits(1000, 2).await;
    let bad_login = || async {
        let (status, headers, _) = get(&router, "/oauth/login?next=/", vec![]).await;
        assert_eq!(status, axum::http::StatusCode::OK);
        let nonce = super::support::set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce");
        let nonce_value = nonce.split_once('=').map(|(_, v)| v).unwrap_or("");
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
        assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    }
    let (status, headers, _) = bad_login().await;
    assert_eq!(status, axum::http::StatusCode::TOO_MANY_REQUESTS);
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
        axum::http::StatusCode::OK,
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
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
}

fn mcp_app(gate: std::sync::Arc<super::OauthGate>) -> axum::Router {
    use crate::api::test_support::{blob_usecase, tool_hub, StubCronState, StubWiki};
    let (tools, _) = tool_hub(
        std::sync::Arc::new(StubWiki),
        blob_usecase(),
        std::sync::Arc::new(StubCronState::default()),
    );
    let state = std::sync::Arc::new(crate::api::McpState {
        bearer: std::sync::Arc::new("test-bearer".to_string()),
        tools,
        oauth: Some(gate),
    });
    crate::api::mcp_router(state)
}

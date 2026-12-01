//! DCR-контракты (#1814): allowlist «всё или ничего», скоупы,
//! кап/TTL, лимитеры — всё по проводу через адаптер.

use super::support::{get, json, post, stand, stand_with_limits};

#[tokio::test]
async fn grok_documented_array_registers() {
    let (router, _, _, _dir) = stand().await;
    let body = serde_json::json!({
        "redirect_uris": [
            "cursor://anysphere.cursor-mcp/oauth/callback",
            "https://www.cursor.com/agents/mcp/oauth/callback",
            "http://localhost:8787/callback",
        ],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    });
    let (status, _, bytes) = post(
        &router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(body.to_string()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CREATED, "DCR Grok");
    let resp: serde_json::Value = json(&bytes);
    assert!(resp["client_id"].as_str().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn foreign_redirect_denies_whole_registration() {
    let (router, _, _, _dir) = stand().await;
    let body = serde_json::json!({
        "redirect_uris": [
            "cursor://anysphere.cursor-mcp/oauth/callback",
            "myapp://evil/cb",
        ],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    });
    let (status, _, _) = post(
        &router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(body.to_string()),
    )
    .await;
    // Политика Deny: провод — 401 и ничего больше.
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn scope_outside_ceiling_is_invalid_client_metadata() {
    let (router, _, _, _dir) = stand().await;
    let body = serde_json::json!({
        "redirect_uris": ["http://127.0.0.1:8099/cb"],
        "grant_types": ["authorization_code"],
        "token_endpoint_auth_method": "none",
        "scope": "admin",
    });
    let (status, _, bytes) = post(
        &router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(body.to_string()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    let resp: serde_json::Value = json(&bytes);
    assert_eq!(resp["error"], "invalid_client_metadata");
}

#[tokio::test]
async fn register_limiter_answers_429_with_retry_after() {
    let (router, _, _, _dir) = stand_with_limits(2, 1000).await;
    let body = serde_json::json!({
        "redirect_uris": ["http://127.0.0.1:8099/cb"],
        "token_endpoint_auth_method": "none",
    });
    let headers = || {
        vec![
            ("content-type", "application/json".to_string()),
            ("x-real-ip", "10.9.9.9".to_string()),
        ]
    };
    for _ in 0..2 {
        let (status, _, _) = post(
            &router,
            "/register",
            headers(),
            axum::body::Body::from(body.to_string()),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::CREATED);
    }
    let (status, headers, _) = post(
        &router,
        "/register",
        headers(),
        axum::body::Body::from(body.to_string()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(axum::http::header::RETRY_AFTER));
}

#[tokio::test]
async fn cap_recovers_after_ttl_sweep() {
    let (router, _, clock, _dir) = stand().await;
    let reg = |i: usize| {
        serde_json::json!({
            "redirect_uris": [format!("http://127.0.0.1:8099/cb{i}")],
            "token_endpoint_auth_method": "none",
        })
        .to_string()
    };
    for i in 0..100 {
        let (status, _, _) = post(
            &router,
            "/register",
            vec![("content-type", "application/json".to_string())],
            axum::body::Body::from(reg(i)),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::CREATED, "регистрация {i}");
    }
    // 101-я при полном сторе — пустой 500 (кап только новых записей).
    let (status, _, _) = post(
        &router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(reg(100)),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    // +31 день: свип сносит неавторизованные, кап восстанавливается.
    clock.advance_ms(31 * 24 * 60 * 60 * 1000);
    let (status, _, _) = post(
        &router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(reg(101)),
    )
    .await;
    assert_eq!(
        status,
        axum::http::StatusCode::CREATED,
        "восстановление после свипа"
    );
}

#[tokio::test]
async fn dead_paths_answer_404() {
    let (router, _, _, _dir) = stand().await;
    for (method_get, uri) in [
        (false, "/introspect"),
        (true, "/introspect"),
        (false, "/device_authorization"),
        (true, "/device_authorization"),
        (true, "/device"),
        (false, "/device"),
    ] {
        let (status, _, _) = if method_get {
            get(&router, uri, vec![]).await
        } else {
            post(&router, uri, vec![], axum::body::Body::empty()).await
        };
        assert_eq!(status, axum::http::StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn lookalike_redirect_is_denied_on_the_wire() {
    let (router, _, _, _dir) = stand().await;
    for uri in [
        "http://127.0.0.1.evil.example/cb",
        "http://127.0.0.1@evil.example/cb",
        "http://[::1].evil.example/cb",
    ] {
        let body = serde_json::json!({
            "redirect_uris": [uri],
            "grant_types": ["authorization_code"],
            "token_endpoint_auth_method": "none",
        });
        let (status, _, _) = post(
            &router,
            "/register",
            vec![("content-type", "application/json".to_string())],
            axum::body::Body::from(body.to_string()),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED, "{uri}");
    }
}

//! Тест-харнес OAuth (#1814): стенд на loopback, управляемые часы.
//! Все проверки — по проводу через роутер; стор доступен через гейт.

use super::OauthGate;
use std::sync::{Arc, Mutex};

pub struct FakeClock {
    now: Mutex<u64>,
}

impl FakeClock {
    pub fn new(start_ms: u64) -> Self {
        Self {
            now: std::sync::Mutex::new(start_ms),
        }
    }

    pub fn advance_ms(&self, delta: u64) {
        *self.now.lock().expect("fake clock lock") += delta;
    }
}

impl uwuwu_usecase::Clock for FakeClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 0,
            weekday: 1,
        }
    }

    fn now_ms(&self) -> u64 {
        *self.now.lock().expect("fake clock lock")
    }
}

pub struct TmpDir {
    path: std::path::PathBuf,
}

impl TmpDir {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn test_dir(prefix: &str) -> TmpDir {
    let path = std::env::temp_dir().join(format!(
        "oauth-{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).expect("oauth test dir");
    TmpDir { path }
}

fn tmpdir() -> TmpDir {
    test_dir("test")
}

/// Стенд: issuer/resource на loopback, пароль `pw`, лимитеры ослаблены
/// (лимиты тестируются отдельно со строгим конфигом).
pub async fn stand() -> (axum::Router, Arc<OauthGate>, Arc<FakeClock>, TmpDir) {
    stand_with_limits(1000, 1000).await
}

pub async fn stand_with_limits(
    register_limit: u32,
    login_limit: u32,
) -> (axum::Router, Arc<OauthGate>, Arc<FakeClock>, TmpDir) {
    let dir = tmpdir();
    let clock = Arc::new(FakeClock::new(1_700_000_000_000));
    let cfg = crate::config::OauthCfg {
        issuer: "http://127.0.0.1:8099".to_string(),
        resource: "http://127.0.0.1:8099/mcp".to_string(),
        password_env: "TEST_OAUTH_PW".to_string(),
        scopes: vec!["mcp:tools".to_string()],
        register_limit,
        register_window_min: 15,
        login_limit,
        login_window_min: 15,
        client_ttl_days: 30,
    };
    let (router, gate) = super::build_oauth(
        &cfg,
        "pw",
        clock.clone() as Arc<dyn uwuwu_usecase::Clock>,
        &dir.path().join("state.json"),
    )
    .await
    .expect("stand oauth");
    (router, gate, clock, dir)
}

pub use axum::http::{HeaderMap, StatusCode};

/// POST по проводу: статус + заголовки + тело.
pub async fn post(
    router: &axum::Router,
    uri: &str,
    headers: Vec<(&str, String)>,
    body: axum::body::Body,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(uri);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = router
        .clone()
        .oneshot(req.body(body).expect("oauth test request"))
        .await
        .expect("oauth test service");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("oauth test body")
        .to_vec();
    (status, headers, bytes)
}

/// GET по проводу.
pub async fn get(
    router: &axum::Router,
    uri: &str,
    headers: Vec<(&str, String)>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().uri(uri);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = router
        .clone()
        .oneshot(
            req.body(axum::body::Body::empty())
                .expect("oauth test request"),
        )
        .await
        .expect("oauth test service");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("oauth test body")
        .to_vec();
    (status, headers, bytes)
}

pub fn set_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap_or("").to_string())
}

pub fn json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    serde_json::from_slice(bytes).expect("oauth test json")
}

/// Верификатор PKCE из RFC 7636 и его S256-challenge.
pub fn pkce_pair() -> (String, String) {
    use base64::Engine as _;
    use sha2::Digest;
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_string();
    let mut hasher = sha2::Sha256::new();
    hasher.update(verifier.as_bytes());
    let digest = hasher.finalize().to_vec();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

pub(crate) fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub struct Issued {
    pub client_id: String,
    pub access: String,
    pub refresh: Option<String>,
}

/// Полный флоу по проводу: DCR → login → authorize → consent → token.
pub async fn full_token(router: &axum::Router, redirect_uri: &str, scope: Option<&str>) -> Issued {
    let client_id = register(router, redirect_uri, scope).await;
    authorize_and_token(router, &client_id, redirect_uri, scope).await
}

/// Только DCR: возвращает client_id.
pub async fn register(router: &axum::Router, redirect_uri: &str, scope: Option<&str>) -> String {
    // 1. DCR.
    let mut reg = serde_json::json!({
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    });
    if let Some(s) = scope {
        reg["scope"] = serde_json::Value::String(s.to_string());
    }
    let (status, _, body) = post(
        router,
        "/register",
        vec![("content-type", "application/json".to_string())],
        axum::body::Body::from(reg.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "DCR: {}",
        String::from_utf8_lossy(&body)
    );
    let reg_resp: serde_json::Value = json(&body);
    reg_resp["client_id"]
        .as_str()
        .expect("client_id")
        .to_string()
}

/// Login → authorize → consent → token для готового client_id.
pub async fn authorize_and_token(
    router: &axum::Router,
    client_id: &str,
    redirect_uri: &str,
    scope: Option<&str>,
) -> Issued {
    let g = grant_code(router, client_id, redirect_uri, scope).await;
    let (status, body) = exchange_code(router, &g.code, client_id, redirect_uri, &g.verifier).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "token: {}",
        String::from_utf8_lossy(&body)
    );
    let tok: serde_json::Value = json(&body);
    Issued {
        client_id: client_id.to_string(),
        access: tok["access_token"].as_str().expect("access").to_string(),
        refresh: tok
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    }
}

pub struct GrantArtifacts {
    pub cookies: String,
    pub code: String,
    pub verifier: String,
}

/// Только логин: возвращает куки сессии. Без assert-ов на authorize.
pub async fn login_cookies(router: &axum::Router) -> String {
    let (status, headers, _) = get(router, "/oauth/login?next=/", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let nonce = set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce cookie");
    let form = format!("password=pw&nonce={}&next=/", enc(&nonce_value(&nonce)));
    let (status, headers, _) = post(
        router,
        "/oauth/login",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", nonce.clone()),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "login");
    let session = set_cookie(&headers, "uwuwu_oauth_session").expect("session cookie");
    format!("{session}; {nonce}")
}

/// Authz-URL для готового client_id (без запроса): тесты сами решают,
/// какой статус ожидать.
pub fn authorize_url(client_id: &str, redirect_uri: &str, scope: Option<&str>) -> (String, String) {
    let (verifier, challenge) = pkce_pair();
    let resource = "http://127.0.0.1:8099/mcp";
    let mut authz = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}",
        enc(client_id),
        enc(redirect_uri),
        enc(&challenge),
        enc(resource)
    );
    if let Some(s) = scope {
        authz.push_str(&format!("&scope={}", enc(s)));
    }
    (authz, verifier)
}

/// Шаги 2–3 отдельно: login + страница согласия (без consent POST).
/// Нужны тестам Deny/CSRF: свежий one-shot на каждую попытку.
pub async fn login_consent_page(
    router: &axum::Router,
    client_id: &str,
    redirect_uri: &str,
    scope: Option<&str>,
) -> (String, String, String) {
    let (_, challenge) = pkce_pair();
    let resource = "http://127.0.0.1:8099/mcp";
    let (status, headers, _) = get(router, "/oauth/login?next=/", vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let nonce = set_cookie(&headers, "uwuwu_oauth_nonce").expect("nonce cookie");
    let form = format!("password=pw&nonce={}&next=/", enc(&nonce_value(&nonce)));
    let (status, headers, _) = post(
        router,
        "/oauth/login",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", nonce.clone()),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "login");
    let session = set_cookie(&headers, "uwuwu_oauth_session").expect("session cookie");
    let cookies = format!("{session}; {nonce}");
    let mut authz = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}",
        enc(client_id),
        enc(redirect_uri),
        enc(&challenge),
        enc(resource),
    );
    if let Some(s) = scope {
        authz.push_str(&format!("&scope={}", enc(s)));
    }
    let (status, _, body) = get(router, &authz, vec![("cookie", cookies.clone())]).await;
    assert_eq!(status, StatusCode::OK, "consent page");
    let page = String::from_utf8_lossy(&body).to_string();
    let csrf = extract_csrf(&page);
    (cookies, csrf, authz)
}

/// Шаги 2–4 отдельно: login + consent → артефакты гранта.
pub async fn grant_code(
    router: &axum::Router,
    client_id: &str,
    redirect_uri: &str,
    scope: Option<&str>,
) -> GrantArtifacts {
    let (verifier, _) = pkce_pair();
    let (cookies, csrf, authz) = login_consent_page(router, client_id, redirect_uri, scope).await;
    let form = format!(
        "csrf_token={}&return_to={}&action=allow",
        enc(&csrf),
        enc(&authz)
    );
    let (status, headers, _) = post(
        router,
        "/oauth/consent",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", cookies.clone()),
        ],
        axum::body::Body::from(form),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "consent");
    let back = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("consent redirect")
        .to_string();
    let (status, headers, _) = get(router, &back, vec![("cookie", cookies.clone())]).await;
    assert_eq!(status, StatusCode::FOUND, "code redirect");
    let location = headers
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("code location")
        .to_string();
    let code = query_value(&location, "code").expect("code");
    GrantArtifacts {
        cookies,
        code,
        verifier,
    }
}

/// Consent POST без assert: тесты негативов проверяют статус сами.
pub async fn post_consent(
    router: &axum::Router,
    cookies: &str,
    csrf: &str,
    authz: &str,
    action: &str,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let form = format!(
        "csrf_token={}&return_to={}&action={}",
        enc(csrf),
        enc(authz),
        action
    );
    post(
        router,
        "/oauth/consent",
        vec![
            (
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            ),
            ("cookie", cookies.to_string()),
        ],
        axum::body::Body::from(form),
    )
    .await
}

/// Шаг 5 отдельно: обмен кода на токены (позволяет подменить verifier).
/// Возвращает сырой ответ: вызывающий проверяет статус сам.
pub async fn exchange_code(
    router: &axum::Router,
    code: &str,
    client_id: &str,
    redirect_uri: &str,
    verifier: &str,
) -> (StatusCode, Vec<u8>) {
    let resource = "http://127.0.0.1:8099/mcp";
    // 5. Token.
    let form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&code_verifier={}&resource={}",
        enc(code),
        enc(redirect_uri),
        enc(client_id),
        enc(verifier),
        enc(resource),
    );
    let (status, _, body) = post(
        router,
        "/token",
        vec![(
            "content-type",
            "application/x-www-form-urlencoded".to_string(),
        )],
        axum::body::Body::from(form),
    )
    .await;
    (status, body)
}

fn nonce_value(cookie: &str) -> String {
    cookie
        .split_once('=')
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

fn extract_csrf(page: &str) -> String {
    let marker = "name=\"csrf_token\" value=\"";
    let start = page
        .find(marker)
        .expect("csrf field")
        .checked_add(marker.len())
        .expect("csrf");
    page[start..]
        .split('"')
        .next()
        .expect("csrf value")
        .to_string()
}

fn query_value(url: &str, name: &str) -> Option<String> {
    url.split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

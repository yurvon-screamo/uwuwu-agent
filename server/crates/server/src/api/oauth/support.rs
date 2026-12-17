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
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut last = std::path::PathBuf::new();
    for _ in 0..100 {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        last = std::env::temp_dir().join(format!(
            "oauth-{prefix}-{}-{}-{seq}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        match std::fs::create_dir(&last) {
            Ok(()) => return TmpDir { path: last },
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("oauth test dir {}: {e}", last.display()),
        }
    }
    panic!(
        "oauth test dir: exhausted 100 attempts, last {}",
        last.display()
    );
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
    stand_inner(register_limit, login_limit, Vec::new()).await
}

/// Стенд с поименованными фабричными клиентами (#2682): гейт знает
/// список, прямой пост такого клиента без `session` обязан отклоняться.
pub async fn stand_with_factory_refs(
    refs: &[&str],
) -> (axum::Router, Arc<OauthGate>, Arc<FakeClock>, TmpDir) {
    stand_inner(
        1000,
        1000,
        refs.iter().map(|r| r.to_string()).collect(),
    )
    .await
}

async fn stand_inner(
    register_limit: u32,
    login_limit: u32,
    factory_actor_refs: Vec<String>,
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
        factory_actor_refs,
    };
    let (router, gate, _server) = super::build_oauth(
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
    let (session, nonce) = login_session(router).await;
    format!("{session}; {nonce}")
}

/// Общий шаг входа: форма → POST → пара кук (сессия + nonce).
/// Один шов для `login_cookies` и `login_consent_page`.
async fn login_session(router: &axum::Router) -> (String, String) {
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
    (session, nonce)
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
    let (session, nonce) = login_session(router).await;
    let cookies = format!("{session}; {nonce}");
    let (authz, _) = authorize_url(client_id, redirect_uri, scope);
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

pub(crate) fn nonce_value(cookie: &str) -> String {
    cookie
        .split_once('=')
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

/// Значение скрытого поля формы по имени: `name="next" value="..."`.
/// Покрывает и `next`/`nonce` логина, и `csrf_token` согласия.
pub(crate) fn extract_input(page: &str, name: &str) -> Option<String> {
    let marker = format!("name=\"{name}\" value=\"");
    let start = page.find(&marker)?.checked_add(marker.len())?;
    let raw = page[start..].split('"').next()?;
    Some(html_unescape(raw))
}

fn html_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn extract_csrf(page: &str) -> String {
    extract_input(page, "csrf_token").expect("csrf field")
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

#[cfg(test)]
mod tests {
    use super::test_dir;
    use std::collections::HashSet;
    use std::sync::Barrier;

    /// Пин #2657: параллельные test_dir с удержанными каталогами обязаны
    /// давать различные пути — иначе два стенда делят oauth-tokens.redb.
    /// Сила пина условна грубым CI-клоком (Low ревью результата #2657):
    /// на машине с мелким разрешением часов снятие SEQ из имени пин не
    /// ловит — зелёная мутационная проба ревью. Безусловный страж потребует
    /// шва часов в test_dir; здесь страж — SEQ+create_dir и серия прогонов.
    #[test]
    fn test_dir_paths_are_distinct_under_parallel_load() {
        let barrier = std::sync::Arc::new(Barrier::new(16));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let dirs: Vec<_> = (0..100).map(|_| test_dir("pin")).collect();
                    barrier.wait();
                    dirs
                })
            })
            .collect();
        let mut dirs = Vec::new();
        for h in handles {
            dirs.extend(h.join().expect("pin thread"));
        }
        assert_eq!(dirs.len(), 1600);
        let paths: Vec<_> = dirs.iter().map(|d| d.path()).collect();
        let distinct: HashSet<_> = paths.iter().collect();
        assert_eq!(distinct.len(), paths.len(), "test_dir paths collide");
        assert!(paths.iter().all(|p| p.exists()), "held dirs must exist");
    }

    /// Пин #2657 (тестер): путь после Drop не переиспользуется процессом —
    /// живой хэндлер redb прежнего стенда не встретит свой путь снова.
    /// Объект — каталог dropped, порог — равенство пути последующих вызовов.
    #[test]
    fn test_dir_path_not_reused_after_drop() {
        let dropped_path = {
            let dir = test_dir("pin_drop");
            let path = dir.path().to_path_buf();
            assert!(path.exists(), "created dir must exist");
            path
        };
        assert!(
            !dropped_path.exists(),
            "drop must remove the dir: {}",
            dropped_path.display()
        );
        let dirs: Vec<_> = (0..100).map(|_| test_dir("pin_drop")).collect();
        assert!(
            dirs.iter().all(|d| d.path() != dropped_path.as_path()),
            "test_dir reused dropped path {}",
            dropped_path.display()
        );
        assert!(dirs.iter().all(|d| d.path().exists()));
    }

    /// Пин #2657 (тестер): параллельные живые стенды открывают разные
    /// oauth-tokens.redb через build_oauth/TokenPersist::open. Объект —
    /// redb-файлы этих стендов, порог — попарное неравенство путей.
    #[tokio::test]
    async fn parallel_stands_hold_distinct_redb_files() {
        let mut stands = Vec::new();
        for _ in 0..8 {
            stands.push(super::stand().await);
        }
        let redb_paths: Vec<_> = stands
            .iter()
            .map(|(_, _, _, dir)| dir.path().join("oauth-tokens.redb"))
            .collect();
        let distinct: HashSet<_> = redb_paths.iter().collect();
        assert_eq!(
            distinct.len(),
            redb_paths.len(),
            "live stands share a redb path: {redb_paths:?}"
        );
        assert!(
            redb_paths.iter().all(|p| p.exists()),
            "each live stand must hold an open redb file: {redb_paths:?}"
        );
    }
}

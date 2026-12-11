//! E2E главного сценария #1814 (гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, секция [oauth]) проходит полный OAuth-флоу
//! MCP-клиента — discovery → DCR → authorize (логин владельца +
//! согласие) → token (PKCE S256) → tools/list + tools/call — и доказывает,
//! что статичный bearer отклоняется (снесён #2318).
//!
//! Ин-процесс контрактные тесты (api::oauth) роутер собирают руками —
//! вайринг build_oauth → merge в живой бинарник этот тест и закрывает.
//! Consumer URL'ов — метаданные AS (registration/authorization/token),
//! как их и читает реальный клиент по спеке.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test oauth_stand_e2e

mod common;

use base64::Engine as _;
use common::stand::{e2e_enabled, mcp_call, spawn_stand, StandOptions};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;

const PASSWORD_ENV: &str = "UWUWU_OAUTH_LOGIN_PASSWORD";
const PASSWORD: &str = "e2e-owner-pass";
const MCP_SCOPE: &str = "mcp:tools";
/// Документированный массив Grok (ранбук/план #1814): весь проходит
/// allowlist; код возвращается на loopback-callback (крайний элемент).
const GROK_REDIRECTS: &[&str] = &[
    "cursor://anysphere.cursor-mcp/oauth/callback",
    "https://www.cursor.com/agents/mcp/oauth/callback",
    "http://localhost:8787/callback",
];
const CALLBACK: &str = "http://localhost:8787/callback";

fn config_extra() -> String {
    "[oauth]\n\
     issuer = \"http://127.0.0.1:{port}\"\n\
     resource = \"http://127.0.0.1:{port}/mcp\"\n\
     password_env = \"UWUWU_OAUTH_LOGIN_PASSWORD\"\n"
        .to_string()
}

/// Каталог стенда убирается и при красном прогоне — хвост в системном
/// temp не остаётся (конвенция соседних e2e).
struct StandTempDir(PathBuf);

impl StandTempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("oauth-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("tmp dir");
        Self(path)
    }
}

impl Drop for StandTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// PKCE-пара — вектор RFC 7636 App. B: верификатор детерминирован,
/// challenge считается движком base64 (URL_SAFE_NO_PAD), как в либе.
fn pkce_pair() -> (String, String) {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_string();
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

/// Значение скрытого поля формы — обратный порядок к `escape` сервера
/// (pages.rs): сущности сначала, `&amp;` последним.
fn hidden_value(page: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let start = page
        .find(&marker)
        .unwrap_or_else(|| panic!("поле {name} не найдено на странице"));
    let rest = &page[start + marker.len()..];
    let end = rest.find('"').expect("закрывающая кавычка");
    rest[..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

fn session_cookie_of(resp: &reqwest::Response) -> String {
    let cookie = resp
        .headers()
        .get("set-cookie")
        .expect("session Set-Cookie")
        .to_str()
        .expect("ascii");
    cookie
        .split(';')
        .next()
        .expect("пара name=value")
        .to_string()
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let q = url.split('?').nth(1)?;
    q.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

fn urlencoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn oauth_client_connects_and_static_bearer_rejected() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = StandTempDir::new();
    let server_env = [(PASSWORD_ENV, PASSWORD)];
    let stand = spawn_stand(
        &dir.0,
        StandOptions {
            mock_env: &[],
            config_extra: &config_extra(),
            server_env: &server_env,
            pre_state: None,
            capture_sessions: false,
        },
    )
    .await;
    let base = format!("http://127.0.0.1:{}", stand.port);
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Гейт: без токена — 401 + challenge с resource_metadata и скоупом.
    let resp = http
        .post(format!("{base}/mcp"))
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .expect("mcp anon");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "401 анонима на /mcp"
    );
    let challenge = resp
        .headers()
        .get("www-authenticate")
        .expect("challenge заголовок")
        .to_str()
        .expect("ascii")
        .to_string();
    assert!(
        challenge.contains("resource_metadata="),
        "challenge: {challenge}"
    );
    assert!(
        challenge.contains(MCP_SCOPE),
        "challenge scope: {challenge}"
    );

    // Discovery: PRM → AS-метаданные; URL'ы флоу — из метаданных, как у
    // реального клиента: реклама authorization_endpoint тоже контракт.
    let prm: Value = http
        .get(format!("{base}/.well-known/oauth-protected-resource"))
        .send()
        .await
        .expect("PRM")
        .json()
        .await
        .expect("PRM json");
    assert_eq!(
        prm["resource"],
        json!(format!("{base}/mcp")),
        "PRM resource"
    );
    let issuer = prm["authorization_servers"][0]
        .as_str()
        .expect("AS в PRM")
        .to_string();
    let as_meta: Value = http
        .get(format!("{issuer}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .expect("AS")
        .json()
        .await
        .expect("AS json");
    assert_eq!(as_meta["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        as_meta["grant_types_supported"],
        json!(["authorization_code", "refresh_token"]),
        "гранты пинены, девайс/credentials нет"
    );
    assert!(
        as_meta.get("device_authorization_endpoint").is_none(),
        "девайс-полей в AS-метаданных нет"
    );
    assert_eq!(
        as_meta["authorization_endpoint"],
        json!(format!("{issuer}/authorize")),
        "рекламируемый authorization_endpoint — живой путь этого же AS"
    );
    let register_ep = as_meta["registration_endpoint"]
        .as_str()
        .expect("registration_endpoint")
        .to_string();
    let auth_ep = as_meta["authorization_endpoint"]
        .as_str()
        .expect("authorization_endpoint")
        .to_string();

    // DCR документированным массивом Grok.
    let resp = http
        .post(register_ep)
        .json(&json!({
            "redirect_uris": GROK_REDIRECTS,
            "grant_types": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await
        .expect("DCR");
    assert_eq!(resp.status(), reqwest::StatusCode::CREATED, "DCR — 201");
    let reg: Value = resp.json().await.expect("DCR json");
    let client_id = reg["client_id"].as_str().expect("client_id").to_string();
    assert!(!client_id.is_empty(), "DCR выдал client_id");

    // Анонимный /authorize → 303 на логин с сохранением исходного URL.
    let (verifier, challenge_s256) = pkce_pair();
    let auth_url = format!(
        "{auth_ep}?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge={challenge_s256}&code_challenge_method=S256&resource={}&scope={}",
        urlencoded(CALLBACK),
        urlencoded(&format!("{base}/mcp")),
        urlencoded(MCP_SCOPE),
    );
    let resp = http.get(&auth_url).send().await.expect("anon authorize");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SEE_OTHER,
        "303 на логин"
    );
    let login_url = resp
        .headers()
        .get("location")
        .expect("location на логин")
        .to_str()
        .expect("ascii")
        .to_string();
    assert!(
        login_url.starts_with("/oauth/login?next="),
        "login redirect: {login_url}"
    );

    // Логин владельца: страница → POST с паролем → 303 ровно на исходный /authorize.
    let login_page = http
        .get(format!("{base}{login_url}"))
        .send()
        .await
        .expect("login page");
    assert_eq!(login_page.status(), reqwest::StatusCode::OK);
    let page = login_page.text().await.expect("login html");
    let nonce = hidden_value(&page, "nonce");
    let next = hidden_value(&page, "next");
    let resp = http
        .post(format!("{base}/oauth/login"))
        .form(&json!({"next": next, "nonce": nonce, "password": PASSWORD}))
        .send()
        .await
        .expect("login post");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SEE_OTHER,
        "303 после логина"
    );
    let back = resp
        .headers()
        .get("location")
        .expect("location назад")
        .to_str()
        .expect("ascii")
        .to_string();
    let auth_path = auth_url.trim_start_matches(base.as_str());
    assert_eq!(back, auth_path, "возврат ровно на исходный /authorize");
    let session_cookie = session_cookie_of(&resp);

    // Согласие: страница называет клиента и скоуп; Allow с CSRF — 303
    // ведёт на исходный /authorize, дальше прыжок по нему.
    let consent_page = http
        .get(&auth_url)
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("consent page");
    assert_eq!(
        consent_page.status(),
        reqwest::StatusCode::OK,
        "страница согласия"
    );
    let page = consent_page.text().await.expect("consent html");
    assert!(page.contains(&client_id), "консент называет клиента");
    assert!(page.contains(MCP_SCOPE), "консент показывает точный скоуп");
    let csrf = hidden_value(&page, "csrf_token");
    let return_to = hidden_value(&page, "return_to");
    let resp = http
        .post(format!("{base}/oauth/consent"))
        .header("Cookie", &session_cookie)
        .form(&json!({"csrf_token": csrf, "return_to": return_to, "action": "allow"}))
        .send()
        .await
        .expect("consent post");
    assert_eq!(resp.status(), reqwest::StatusCode::SEE_OTHER, "Allow → 303");
    let consent_back = resp
        .headers()
        .get("location")
        .expect("location после согласия")
        .to_str()
        .expect("ascii")
        .to_string();
    assert_eq!(
        consent_back, auth_path,
        "Allow возвращает на исходный /authorize"
    );

    // Код на redirect_uri клиента (iss-параметр по спеке OAuth 2.1).
    let resp = http
        .get(format!("{base}{consent_back}"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .expect("authorize after consent");
    assert_eq!(resp.status(), reqwest::StatusCode::FOUND, "302 с кодом");
    let redirect = resp
        .headers()
        .get("location")
        .expect("redirect с кодом")
        .to_str()
        .expect("ascii")
        .to_string();
    assert!(
        redirect.starts_with(CALLBACK),
        "код на callback: {redirect}"
    );
    assert!(redirect.contains("iss="), "iss-параметр: {redirect}");
    let code = query_param(&redirect, "code").expect("code в redirect");

    // Обмен кода: PKCE-verifier + resource → access + refresh.
    let token_ep = as_meta["token_endpoint"].as_str().expect("token_endpoint");
    let resp = http
        .post(token_ep)
        .form(&json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": client_id,
            "redirect_uri": CALLBACK,
            "code_verifier": verifier,
            "resource": format!("{base}/mcp"),
        }))
        .send()
        .await
        .expect("token post");
    assert_eq!(resp.status(), reqwest::StatusCode::OK, "token — 200");
    let tokens: Value = resp.json().await.expect("token json");
    let access = tokens["access_token"].as_str().expect("access_token");
    assert_eq!(
        tokens["scope"],
        json!(MCP_SCOPE),
        "токен в скоупе mcp:tools"
    );
    assert!(
        tokens["refresh_token"].as_str().is_some(),
        "refresh выдаётся"
    );

    // OAuth-токен открывает /mcp: и list, и call (Gherkin: «может
    // вызвать один из них»); статичный bearer и чужой — нет.
    let resp = http
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {access}"))
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .expect("mcp oauth");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::OK,
        "OAuth-токен проходит гейт"
    );
    let body: Value = resp.json().await.expect("tools/list json");
    assert!(
        body["result"]["tools"]
            .as_array()
            .is_some_and(|t| !t.is_empty()),
        "tools/list вернул тулы"
    );
    let called = mcp_call(
        &http,
        stand.port,
        access,
        "task_list",
        json!({"project":"stand"}),
    )
    .await;
    assert_eq!(
        called, "[]",
        "tools/call с OAuth-токеном отработал на живом гейте"
    );
    let resp = http
        .post(format!("{base}/mcp"))
        .header("Authorization", "Bearer stand-e2e-bearer")
        .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .send()
        .await
        .expect("mcp static bearer");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "статичный bearer отклоняется: только OAuth (#2318)"
    );
    let resp = http
        .post(format!("{base}/mcp"))
        .header("Authorization", "Bearer foreign-token")
        .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}))
        .send()
        .await
        .expect("mcp foreign");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "чужой токен — 401"
    );

    // Погашенные пути остаются погашенными на живом бинарнике.
    for path in ["/device_authorization", "/device", "/introspect"] {
        let resp = http
            .post(format!("{base}{path}"))
            .send()
            .await
            .expect("device path");
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::NOT_FOUND,
            "{path} — 404"
        );
    }
}

//! E2E главного сценария #1814 (гейт UWUWU_E2E=1): живой uwuwu-server
//! (hub driver=memory, секция [oauth]) проходит полный OAuth-флоу
//! MCP-клиента — discovery → DCR → authorize (логин владельца +
//! согласие) → token (PKCE S256) → tools/list — и держит статичный
//! bearer рядом (сосуществование), то, что тестировщик гонял руками
//! на стенде scratch/standB.
//!
//! Ин-процесс контрактные тесты (api::oauth) роутер собирают руками —
//! вайринг build_oauth → merge в живой бинарник этот тест и закрывает.
//!
//! Запуск: UWUWU_E2E=1 cargo test -p uwuwu-server --test oauth_stand_e2e

mod common;

use common::stand::{e2e_enabled, spawn_stand, StandOptions, BEARER};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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

/// PKCE-пара: verifier → S256-challenge (base64url без паддинга, RFC 7636).
/// Verifier — hex от sha256(seed): 64 символа из unreserved-алфавита,
/// либа бракует короткие верификаторы (43–128, RFC 7636 §4.1) как
/// даунгрейд — ручной 64-символьный формат и воспроизводим.
fn pkce() -> (String, String) {
    let seed = format!(
        "e2e-verifier-seed-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let digest = Sha256::digest(seed.as_bytes());
    let verifier: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let challenge = base64url_nopad(&Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// Base64url без паддинга: свой компактный энкодер (6-битные группы),
/// внешняя зависимость в тесты не заводится.
fn base64url_nopad(bytes: &[u8]) -> String {
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHA[(n >> 18) as usize & 63] as char);
        out.push(ALPHA[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHA[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHA[n as usize & 63] as char);
        }
    }
    out
}

/// Значение скрытого поля формы (HTML-unescape сущностей страниц).
fn hidden_value(page: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let start = page
        .find(&marker)
        .unwrap_or_else(|| panic!("поле {name} не найдено на странице"));
    let rest = &page[start + marker.len()..];
    let end = rest.find('"').expect("закрывающая кавычка");
    rest[..end]
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x27;", "'")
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

#[test]
fn encoder_matches_rfc4648_base64url() {
    // пин хелпера: эталон посчитан python base64.urlsafe_b64encode + strip '='
    assert_eq!(
        base64url_nopad(&Sha256::digest(b"e2e-verifier-123")),
        "trs0ESdyXVl3LmIQpcTwY9kUutAJeMXsHg1cZgld1FA"
    );
}

#[tokio::test]
async fn oauth_client_connects_and_bearer_survives() {
    if !e2e_enabled() {
        println!("e2e выключен: UWUWU_E2E=1 для пробы живого стенда");
        return;
    }
    let dir = std::env::temp_dir().join(format!("uwuwu-oauth-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");
    let server_env = [(PASSWORD_ENV, PASSWORD)];
    let stand = spawn_stand(
        &dir,
        StandOptions {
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

    // Discovery: PRM → AS-метаданные.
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
    let register_ep = as_meta["registration_endpoint"]
        .as_str()
        .expect("registration_endpoint")
        .to_string();

    // DCR документированным массивом Grok.
    let reg: Value = http
        .post(register_ep)
        .json(&json!({
            "redirect_uris": GROK_REDIRECTS,
            "grant_types": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await
        .expect("DCR")
        .json()
        .await
        .expect("DCR json");
    let client_id = reg["client_id"].as_str().expect("client_id").to_string();
    assert!(!client_id.is_empty(), "DCR выдал client_id");

    // Анонимный /authorize → 303 на логин с сохранением исходного URL.
    let (verifier, challenge_s256) = pkce();
    let auth_url = format!(
        "{base}/authorize?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge={challenge_s256}&code_challenge_method=S256&resource={}&scope={}",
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

    // Согласие: страница называет клиента и скоуп; Allow с CSRF.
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

    // Код на redirect_uri клиента (iss-параметр по спеке OAuth 2.1).
    let resp = http
        .get(&auth_url)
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
    let tokens: Value = http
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
        .expect("token post")
        .json()
        .await
        .expect("token json");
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

    // OAuth-токен открывает /mcp; статичный bearer жив рядом; чужой — нет.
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
    let resp = http
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {BEARER}"))
        .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .send()
        .await
        .expect("mcp static bearer");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::OK,
        "статичный bearer соседствует с OAuth"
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

    let _ = std::fs::remove_dir_all(&dir);
}

//! Форма логина веб-UI (#2366): пароль из env UWUWU_OPENCODE_PASSWORD
//! ставится кукой гейта oc_gate (значение — AppState.gate_cookie),
//! дальше браузер шлёт её same-origin fetch как раньше. Без пароля
//! или гейта на сервере — честный 503, вход никак не выдать.

use super::http::AppState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::sync::Arc;
use subtle::ConstantTimeEq;

fn sanitize_next(raw: &str) -> String {
    if raw.starts_with('/') && !raw.starts_with("//") {
        raw.to_string()
    } else {
        "/".into()
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

fn form_page(next: &str, error: bool) -> String {
    let err = if error {
        "<p style=\"color:#f87171\">Неверный логин или пароль</p>"
    } else {
        ""
    };
    format!(
        "<!doctype html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>uwuwu — вход</title></head>\
         <body style=\"margin:0;min-height:100vh;display:flex;align-items:center;\
         justify-content:center;background:#0b0d0e;color:#edf0f3;\
         font-family:system-ui,sans-serif\">\
         <form method=\"post\" action=\"/login\" \
         style=\"width:300px;border:1px solid #262b30;padding:24px\">\
         <h1 style=\"font-size:18px;margin:0 0 16px;color:#8fd1b5\">uwuwu</h1>{err}\
         <input type=\"hidden\" name=\"next\" value=\"{}\">\
         <input type=\"password\" name=\"password\" required autofocus \
         placeholder=\"Пароль\" autocomplete=\"current-password\" \
         style=\"width:100%;box-sizing:border-box;padding:8px;margin-bottom:12px;\
         background:#111416;color:#edf0f3;border:1px solid #262b30\">\
         <button type=\"submit\" style=\"width:100%;padding:8px;\
         background:#8fd1b5;color:#082419;border:0;font-weight:600\">Войти</button>\
         </form></body></html>",
        esc(next)
    )
}

fn page(status: StatusCode, html: String) -> Response {
    let mut h = HeaderMap::new();
    h.insert(
        header::CONTENT_TYPE,
        "text/html; charset=utf-8".parse().unwrap(),
    );
    h.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    (status, h, html).into_response()
}

fn redirect(location: &str) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, location.parse().unwrap());
    (StatusCode::SEE_OTHER, h, "").into_response()
}

fn json_response(status: StatusCode, value: serde_json::Value) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    (status, h, serde_json::to_string(&value).unwrap()).into_response()
}

/// Значение Set-Cookie гейта (#2416): `cookie` — полный префикс
/// `oc_gate=<значение>` из AppState; очистка — пустое значение и
/// Max-Age=0 при тех же Path/HttpOnly/Secure/SameSite.
fn cookie_header(cookie: &str, clear: bool) -> String {
    if clear {
        let name = cookie.split('=').next().unwrap_or("oc_gate");
        format!("{name}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0")
    } else {
        format!("{cookie}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=2592000")
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"))
}

/// Разбор JSON-ветки логина (#2416): `{password: string, next?: string}`.
/// Битый JSON и отсутствующее/нестроковое поле password — None (400);
/// нестроковый next игнорируется ("/"), как мусорный next формы.
fn parse_json_login(body: &[u8]) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let password = v.get("password")?.as_str()?.to_string();
    let next = v
        .get("next")
        .and_then(|n| n.as_str())
        .unwrap_or("/")
        .to_string();
    Some((password, sanitize_next(&next)))
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_form(body: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(body);
    let mut password = String::new();
    let mut next = "/".to_string();
    for pair in text.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "password" => password = pct_decode(v),
                "next" => next = pct_decode(v),
                _ => {}
            }
        }
    }
    (password, sanitize_next(&next))
}

/// Экран логина теперь часть общего UI (#2416): отдельный HTML-документ
/// исчез, GET /login всегда редиректит на `/` — шелл либо покажет
/// приложение (кука есть), либо экран входа. Маршрут сохранён для
/// старых ссылок/закладок.
async fn login_page() -> Response {
    redirect("/")
}

/// Выход из приложения (#2416): сброс куки гейта тем же набором
/// атрибутов, JSON 200 для UI. Идемпотентно: без настроенного гейта
/// имя куки по умолчанию, ответа всё равно 200.
async fn logout(State(state): State<Arc<AppState>>) -> Response {
    let cookie = state
        .gate_cookie
        .as_ref()
        .map(|c| c.as_str().to_string())
        .unwrap_or_else(|| "oc_gate=".into());
    let mut h = HeaderMap::new();
    h.insert(
        header::SET_COOKIE,
        cookie_header(&cookie, true).parse().unwrap(),
    );
    h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    (StatusCode::OK, h, "{\"ok\":true}").into_response()
}

async fn login_submit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
) -> Response {
    // JSON-ветка (#2416) — вход из экрана общего UI; форма (без
    // Content-Type: application/json) — прежний HTML-контур, обе ветки
    // делят парсер пароля, куку и один инстанс лимитера (#2383, C1).
    let json_branch = is_json(&headers);
    let (Some(expected), Some(cookie)) = (&state.login_password, &state.gate_cookie) else {
        return if json_branch {
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({ "error": "Логин на этом сервере не настроен." }),
            )
        } else {
            page(
                StatusCode::SERVICE_UNAVAILABLE,
                "<!doctype html><title>uwuwu</title><p>Логин на этом сервере не настроен.</p>"
                    .into(),
            )
        };
    };
    // Лимит попыток (#2383) считается до сверки пароля: попытка сверх
    // окна на IP — 429 даже с верным паролем, успех сбрасывает счётчик.
    let ip = super::oauth::routes::helpers::client_ip(&headers, &extensions);
    if let Err(retry) = state.web_login_limiter.check(&ip) {
        tracing::warn!(event = "webui.login_limited", ip = %ip, "лимит попыток веб-логина");
        let mut h = HeaderMap::new();
        h.insert(header::RETRY_AFTER, retry.to_string().parse().unwrap());
        if json_branch {
            h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
            // retry_after в теле (#2531 S5): транспортный слой UI заголовок
            // Retry-After не пробрасывает, экран входа читает остаток из JSON.
            let body = serde_json::json!({ "error": "rate limited", "retry_after": retry })
                .to_string();
            return (StatusCode::TOO_MANY_REQUESTS, h, body).into_response();
        }
        return (StatusCode::TOO_MANY_REQUESTS, h, "rate limited").into_response();
    }
    let (password, next) = if json_branch {
        match parse_json_login(&body) {
            Some(parsed) => parsed,
            None => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({ "error": "bad request" }),
                )
            }
        }
    } else {
        parse_form(&body)
    };
    let ok = password.len() == expected.len()
        && bool::from(password.as_bytes().ct_eq(expected.as_bytes()));
    if !ok {
        return if json_branch {
            // Форма 401 (#2531 S5): эталон login_error — «Неверный логин
            // или пароль» + attempts_left из остатка окна IpLimiter
            // (check выше уже посчитал эту попытку).
            let attempts_left = state.web_login_limiter.remaining(&ip);
            json_response(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({
                    "error": "Неверный логин или пароль",
                    "attempts_left": attempts_left,
                }),
            )
        } else {
            page(StatusCode::UNAUTHORIZED, form_page(&next, true))
        };
    }
    state.web_login_limiter.reset(&ip);
    if json_branch {
        let mut h = HeaderMap::new();
        h.insert(
            header::SET_COOKIE,
            cookie_header(cookie.as_str(), false).parse().unwrap(),
        );
        h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        let body_out = serde_json::json!({ "ok": true, "next": next }).to_string();
        return (StatusCode::OK, h, body_out).into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, next.parse().unwrap());
    h.insert(
        header::SET_COOKIE,
        cookie_header(cookie.as_str(), false).parse().unwrap(),
    );
    (StatusCode::SEE_OTHER, h, "").into_response()
}

pub fn router(_state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/login", get(login_page).post(login_submit))
        .route("/logout", axum::routing::post(logout))
}

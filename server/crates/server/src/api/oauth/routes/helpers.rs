//! Общие хелперы OAuth-роутов: куки, IP клиента, Set-Cookie.

use axum::http::{Extensions, HeaderMap};
use std::net::SocketAddr;

/// Cookie из заголовка: первое точное совпадение имени.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(axum::http::header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| {
            let (k, v) = part.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
        .next()
}

/// IP клиента: Railway перезаписывает `X-Real-IP` на edge, спуфинг
/// невозможен; fallback — peer соединения, последний шанс — общий
/// бакет стенда (последовательные пробы, не прод).
pub fn client_ip(headers: &HeaderMap, extensions: &Extensions) -> String {
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
    {
        return ip.to_string();
    }
    if let Some(addr) = extensions.get::<axum::extract::ConnectInfo<SocketAddr>>() {
        return addr.0.ip().to_string();
    }
    "direct".to_string()
}

pub fn set_cookie(name: &str, value: &str, max_age: Option<u64>) -> String {
    let mut cookie = format!("{name}={value}; HttpOnly; Secure; SameSite=Lax; Path=/");
    if let Some(secs) = max_age {
        cookie.push_str(&format!("; Max-Age={secs}"));
    }
    cookie
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

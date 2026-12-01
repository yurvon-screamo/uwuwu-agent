//! Хостовые страницы OAuth (#1814): логин владельца и согласие.
//! Минимальные функциональные формы без дизайн-системы: называют
//! клиента и точный скоуп, Allow/Deny — двумя равными кнопками.

/// HTML-escape интерполяций: consent доверяет только своим данным.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Разбор `application/x-www-form-urlencoded` в пары (regex запрещён).
pub fn parse_form(body: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in body.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        map.insert(decode(k), decode(v));
    }
    map
}

/// Байты собираются и декодируются как UTF-8 целиком: Latin-1 на
/// не-ASCII ломал бы не-ASCII пароль владельца молчаливым 401.
fn decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => bytes.push(b' '),
            b'%' if i + 2 < raw.len() => {
                if let (Some(h), Some(l)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2])) {
                    bytes.push(h << 4 | l);
                    i += 2;
                } else {
                    bytes.push(b'%');
                }
            }
            b => bytes.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `return_to` — только origin-relative путь без управляющих символов:
/// WHATWG вырезает TAB/CR/LF из URL, превращая `/TAB/evil.example`
/// в `//evil.example` — проверку обходит любой байт < 0x20 и 0x7F.
pub fn valid_return_to(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'/') {
        return false;
    }
    if bytes.iter().any(|b| *b < 0x20 || *b == 0x7f) {
        return false;
    }
    let sep = |b: Option<&u8>| matches!(b, Some(b'/') | Some(b'\\'));
    !sep(bytes.get(1))
}

/// Ключ one-shot одобрения: запрос целиком, не «клиент согласился».
/// Длина впереди — разделитель внутри scope/client_id не размывает ключ.
pub fn approval_key(client_id: &str, scope: &str) -> String {
    format!("{}|{client_id}|{scope}", client_id.len())
}

/// HTML-ответ хоста: без кэширования и без фреймов (defense-in-depth;
/// кликджекинг уже закрыт `SameSite=Lax` сессии).
pub fn html_response(status: axum::http::StatusCode, page: String) -> oauth_as::http::Response {
    let mut resp = oauth_as::http::Response::new(oauth_as::http::Body::from(
        oauth_as::http::Bytes::from(page),
    ));
    resp.headers_mut().insert(
        "content-type",
        "text/html; charset=utf-8"
            .parse()
            .expect("oauth html ctype"),
    );
    resp.headers_mut().insert(
        "cache-control",
        "no-store".parse().expect("oauth html cache"),
    );
    resp.headers_mut()
        .insert("x-frame-options", "DENY".parse().expect("oauth html frame"));
    *resp.status_mut() =
        axum::http::StatusCode::from_u16(status.as_u16()).expect("oauth html status");
    resp
}

/// Страница логина владельца: пароль + скрытые next/nonce.
pub fn login_page(next: &str, nonce: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Login</title></head>\
        <body><h1>Owner login</h1>\
        <form method=\"post\" action=\"/oauth/login\">\
        <input type=\"hidden\" name=\"nonce\" value=\"{}\">\
        <input type=\"hidden\" name=\"next\" value=\"{}\">\
        <p><label>Password: <input type=\"password\" name=\"password\"></label></p>\
        <p><button type=\"submit\">Sign in</button></p>\
        </form></body></html>",
        escape(nonce),
        escape(next),
    )
}

/// Страница согласия: клиент, точный скоуп, Allow/Deny равными.
pub fn consent_page(
    client_id: &str,
    scope: &str,
    redirect_host: &str,
    return_to: &str,
    csrf: &str,
) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Authorize</title></head>\
        <body><h1>Authorize access</h1>\
        <p><strong>{}</strong> is asking to act on your behalf.</p>\
        <p>Redirect back to: <code>{}</code></p>\
        <p>It will be allowed to:</p><ul><li><code>{}</code></li></ul>\
        <form method=\"post\" action=\"/oauth/consent\">\
        <input type=\"hidden\" name=\"csrf_token\" value=\"{}\">\
        <input type=\"hidden\" name=\"return_to\" value=\"{}\">\
        <button type=\"submit\" name=\"action\" value=\"allow\">Allow</button>\
        <button type=\"submit\" name=\"action\" value=\"deny\">Deny</button>\
        </form></body></html>",
        escape(client_id),
        escape(redirect_host),
        escape(scope),
        escape(csrf),
        escape(return_to),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_to_rejects_open_redirects() {
        assert!(valid_return_to("/authorize?client_id=x"));
        assert!(!valid_return_to("https://evil.example/"));
        assert!(!valid_return_to("//evil.example/"));
        assert!(!valid_return_to("/\\evil.example/"));
        assert!(!valid_return_to(""));
        // WHATWG вырезает TAB/CR/LF: такие пути вели бы на чужой хост.
        assert!(!valid_return_to("/\t/evil.example"));
        assert!(!valid_return_to("/\n/evil.example"));
        assert!(!valid_return_to("/\r/evil.example"));
        assert!(!valid_return_to("/\u{7f}/evil.example"));
    }

    #[test]
    fn decode_keeps_utf8() {
        let form = parse_form("password=%D0%BF%D0%B0%D1%80%D0%BE%D0%BB%D1%8C&next=%2F");
        assert_eq!(form.get("password").map(String::as_str), Some("пароль"));
        assert_eq!(form.get("next").map(String::as_str), Some("/"));
    }

    #[test]
    fn escape_neutralizes_markup() {
        assert_eq!(
            escape("<script>alert(1)</script>"),
            "&lt;script&gt;alert(1)&lt;/script&gt;"
        );
    }
}

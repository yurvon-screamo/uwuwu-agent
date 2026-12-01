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

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(' '),
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4 | l) as char);
                    i += 2;
                } else {
                    out.push('%');
                }
            }
            b => out.push(b as char),
        }
        i += 1;
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `return_to` — только origin-relative: абсолютный URL здесь —
/// open redirect на репутации authorization server.
pub fn valid_return_to(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'/') {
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
    }

    #[test]
    fn escape_neutralizes_markup() {
        assert_eq!(
            escape("<script>alert(1)</script>"),
            "&lt;script&gt;alert(1)&lt;/script&gt;"
        );
    }
}

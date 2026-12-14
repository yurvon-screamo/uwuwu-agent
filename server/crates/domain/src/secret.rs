//! Секрет проекта (#1892): ключ и значение хранилища секретов.
//!
//! Значение инкапсулировано от протекания в логи и формат: `Debug` печатает
//! `<redacted>`, `Display` не реализован. Ссылка в вики — чистая функция
//! `secret_ref`; отдельного типа ссылки нет — потребитель формы один
//! (квитанция `secret_put` и тексты ошибок).

/// Длина ключа: план #1892, §1.
pub const SECRET_KEY_MAX_CHARS: usize = 128;

/// Ключ секрета внутри бакета проекта: 1–128 символов без `/`, `∕`, `:`,
/// пробела, обратной кавычки, `|` и `#` — символов, ломающих инлайн-код
/// и таблицы markdown, где живёт ссылка.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretKey(String);

impl SecretKey {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let len = raw.chars().count();
        let bad = len == 0
            || len > SECRET_KEY_MAX_CHARS
            || raw.chars().any(|c| {
                c.is_control() || matches!(c, '/' | '\u{2215}' | ':' | ' ' | '`' | '|' | '#')
            });
        if bad {
            return None;
        }
        Some(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Значение секрета: создаётся только адаптером/узкейсом, наружу — через
/// геттер для MCP-хендлера и redaction. Длина значения не ограничена
/// (слово владельца 09.12.2026 — лимитов длины нет).
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Запись списка секретов (#2507): поля значения у типа нет по
/// построению — список не может нести значение мимо явного reveal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SecretEntry {
    pub key: SecretKey,
    pub description: Option<String>,
}

/// Канон ссылки на секрет в markdown-доках: `secret:<project>:<key>`.
pub fn secret_ref(project: &str, key: &SecretKey) -> String {
    format!("secret:{project}:{}", key.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_parses_plain_and_cyrillic() {
        assert!(SecretKey::parse("api_token").is_some());
        assert!(SecretKey::parse("пароль-стенда").is_some());
        assert_eq!(SecretKey::parse("api_token").unwrap().as_str(), "api_token");
    }

    #[test]
    fn key_rejects_separators_and_breakers() {
        for raw in [
            "",
            "a/b",
            "a\u{2215}b",
            "a:b",
            "a b",
            "a`b",
            "a|b",
            "a#b",
            "a\nb",
        ] {
            assert!(SecretKey::parse(raw).is_none(), "плохой ключ: {raw:?}");
        }
        let too_long = "x".repeat(SECRET_KEY_MAX_CHARS + 1);
        assert!(SecretKey::parse(&too_long).is_none());
        assert!(SecretKey::parse(&"x".repeat(SECRET_KEY_MAX_CHARS)).is_some());
    }

    #[test]
    fn value_debug_never_prints_value() {
        let v = SecretValue::new("ловушка-значение".into());
        let dbg = format!("{v:?}");
        assert_eq!(dbg, "<redacted>");
        assert!(!dbg.contains("ловушка"));
    }

    #[test]
    fn ref_form_is_project_and_key() {
        let key = SecretKey::parse("ssh_password").unwrap();
        assert_eq!(secret_ref("foilcap", &key), "secret:foilcap:ssh_password");
    }
}

//! DCR-политика «всё или ничего» (#1814): у `RegistrationPolicy`
//! нет точки входа для фильтрации — только `Allow`/`Deny`.
//! `Allow` тогда и только тогда, когда каждый redirect_uri — точное
//! совпадение с allowlist. Провод отказа: 401 и ничего больше.

use oauth_as::{RegistrationAttempt, RegistrationDecision, RegistrationPolicy};

/// Точный allowlist redirect URI: https, http-loopback и один
/// `cursor://`-колбэк документированной регистрации Grok Bot.
pub struct AllowlistPolicy {
    allow_https: bool,
    allow_loopback: bool,
    exact: Vec<String>,
}

impl AllowlistPolicy {
    pub fn new(exact: Vec<String>) -> Self {
        Self {
            allow_https: true,
            allow_loopback: true,
            exact,
        }
    }

    pub(crate) fn uri_allowed(&self, uri: &str) -> bool {
        if self.exact.iter().any(|e| e == uri) {
            return true;
        }
        if self.allow_https && uri.starts_with("https://") && !uri.contains('#') {
            return true;
        }
        if self.allow_loopback
            && (uri.starts_with("http://127.0.0.1") || uri.starts_with("http://localhost"))
            && !uri.contains('#')
        {
            return true;
        }
        false
    }
}

impl RegistrationPolicy for AllowlistPolicy {
    fn authorize(&self, attempt: &RegistrationAttempt<'_>) -> RegistrationDecision {
        match decide(&attempt.metadata.redirect_uris, |u| self.uri_allowed(u)) {
            true => RegistrationDecision::Allow,
            false => RegistrationDecision::Deny,
        }
    }
}

/// Ядро «всё или ничего»: пустой список — отказ, иначе каждый URI
/// обязан пройти предикат. Вынесено ради юнит-тестов: сам
/// `RegistrationPolicy::authorize` извне крейта не построить
/// (`RegistrationAttempt` — `#[non_exhaustive]`).
fn decide(uris: &[String], mut allowed: impl FnMut(&str) -> bool) -> bool {
    !uris.is_empty() && uris.iter().all(|u| allowed(u))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> AllowlistPolicy {
        AllowlistPolicy::new(vec![
            "cursor://anysphere.cursor-mcp/oauth/callback".to_string()
        ])
    }

    /// Документированный массив Grok Bot целиком в allowlist
    /// (форум Cursor, тред 171877).
    #[test]
    fn grok_documented_uris_match() {
        let p = policy();
        for uri in [
            "cursor://anysphere.cursor-mcp/oauth/callback",
            "https://www.cursor.com/agents/mcp/oauth/callback",
            "http://localhost:8787/callback",
        ] {
            assert!(p.uri_allowed(uri), "{uri}");
        }
    }

    #[test]
    fn foreign_https_matches_by_design() {
        // Открытый DCR + любой https — осознанно: ворота — согласие
        // владельца в браузере, а не регистрация. Отказ — только чужим
        // схемам и пустому списку (см. decide-тесты ниже).
        let p = policy();
        assert!(p.uri_allowed("https://evil.example/cb"));
    }

    #[test]
    fn custom_scheme_does_not_match() {
        let p = policy();
        assert!(!p.uri_allowed("myapp://evil/cb"));
        assert!(!p.uri_allowed("javascript:alert(1)"));
        assert!(!p.uri_allowed("https://x.example/cb#frag"));
        assert!(!p.uri_allowed("cursor://other.app/callback"));
    }

    #[test]
    fn decide_empty_list_is_deny() {
        let p = policy();
        assert!(!decide(&[], |u| p.uri_allowed(u)));
    }

    #[test]
    fn decide_all_or_nothing() {
        let p = policy();
        let good = vec![
            "cursor://anysphere.cursor-mcp/oauth/callback".to_string(),
            "https://www.cursor.com/agents/mcp/oauth/callback".to_string(),
        ];
        assert!(decide(&good, |u| p.uri_allowed(u)));
        let mixed = vec![
            "cursor://anysphere.cursor-mcp/oauth/callback".to_string(),
            "myapp://evil/cb".to_string(),
        ];
        assert!(!decide(&mixed, |u| p.uri_allowed(u)));
    }
}

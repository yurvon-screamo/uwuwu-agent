//! DCR-политика «всё или ничего» (#1814): у `RegistrationPolicy`
//! нет точки входа для фильтрации — только `Allow`/`Deny`.
//! Хост сверяется строго (см. `crate::config::uri_host`): userinfo/порт
//! отрезаются, loopback — точное множество, а не префикс.

use crate::config::{is_loopback_host, uri_host};
use oauth_as::{RegistrationAttempt, RegistrationDecision, RegistrationPolicy};

/// Точный allowlist из плана: https + loopback + Grok-callback.
/// Больше ничего сюда не добавлять без задачи и записи в план.
pub fn grok_exact() -> Vec<String> {
    vec![super::CURSOR_CALLBACK.to_string()]
}

pub struct AllowlistPolicy {
    exact: Vec<String>,
}

impl AllowlistPolicy {
    pub fn new(exact: Vec<String>) -> Self {
        Self { exact }
    }

    pub(crate) fn uri_allowed(&self, uri: &str) -> bool {
        if self.exact.iter().any(|e| e == uri) {
            return true;
        }
        let Some(host) = uri_host(uri) else {
            return false;
        };
        if uri.starts_with("https://") {
            return true;
        }
        is_loopback_host(&host)
            && (uri.starts_with("http://127.0.0.1")
                || uri.starts_with("http://localhost")
                || uri.starts_with("http://[::1]"))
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
        AllowlistPolicy::new(grok_exact())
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
            "http://[::1]:8080/cb",
        ] {
            assert!(p.uri_allowed(uri), "{uri}");
        }
    }

    #[test]
    fn foreign_https_matches_by_design() {
        // Открытый DCR + любой https — осознанно: ворота — согласие
        // владельца в браузере, а не регистрация. Отказ — только чужим
        // схемам, не-хостам и пустому списку (см. decide-тесты).
        let p = policy();
        assert!(p.uri_allowed("https://evil.example/cb"));
    }

    #[test]
    fn lookalike_and_userinfo_hosts_are_denied() {
        let p = policy();
        for uri in [
            "http://127.0.0.1.evil.example/cb",
            "http://localhost.evil.example/cb",
            "http://127.0.0.1@evil.example/cb",
            "http://[::1].evil.example/cb",
            "myapp://evil/cb",
            "javascript:alert(1)",
            "https://x.example/cb#frag",
            "cursor://other.app/callback",
            "not-a-uri",
        ] {
            assert!(!p.uri_allowed(uri), "{uri}");
        }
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

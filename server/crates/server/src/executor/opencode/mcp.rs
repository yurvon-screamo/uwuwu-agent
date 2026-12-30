//! Префлайт MCP-авторизации спавна (#2519, UC-1): `GET /mcp` opencode
//! serve за директорией создаваемой сессии. Живой стенд opencode 2.4.2
//! (С0): query — deepObject `location[directory]` (плоский `directory`
//! игнорируется, откат к cwd serve); запрос за свежей директорией без
//! сессий сам доводит сервер до connected (первая проба — пустой data,
//! повторная ~1 с — connected) — ветка A: проба до создания сессии.

mod context;

use super::*;
use context::{mcp_http_context, with_mcp_directory};

/// Бюджет опроса transient-статусов пробы (суммарно).
const MCP_PREFLIGHT_BUDGET_MS: u64 = 10_000;
/// Интервал опроса transient-статусов.
const MCP_PREFLIGHT_POLL_MS: u64 = 500;

/// Вердикт одной пробы по телу ответа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum McpProbe {
    /// `uwuwu` == connected — спавн разрешён.
    Connected,
    /// `pending` или записи нет — стартовое состояние свежей локации,
    /// опрос продолжается в пределах бюджета.
    Transient,
    /// Терминальный статус записи (`needs_auth|failed|disabled|…`).
    Terminal(String),
}

/// Статус записи `uwuwu` в ответе `GET /mcp`: форма 2.4.2 —
/// `{location, data:[{name, status:{status}}]}`.
pub(crate) fn mcp_uwuwu_probe(resp: &Value) -> McpProbe {
    let Some(entries) = resp["data"].as_array() else {
        return McpProbe::Transient;
    };
    let Some(entry) = entries.iter().find(|e| e["name"].as_str() == Some("uwuwu")) else {
        return McpProbe::Transient;
    };
    match entry["status"]["status"].as_str() {
        Some("connected") => McpProbe::Connected,
        Some("pending") => McpProbe::Transient,
        Some(other) => McpProbe::Terminal(other.to_string()),
        None => McpProbe::Transient,
    }
}

/// Классификация HTTP-исхода пробы (#2519, таблица решения 2):
/// не-2xx — громкий `Session` через `check()` с причиной из тела ответа
/// и каталогом пробы (uwuwu#3396: 404 может быть `LocationNotFound`,
/// а не отсутствием ручки); 2xx разбирает `mcp_uwuwu_probe`.
pub(crate) fn classify_mcp_http(
    status: reqwest::StatusCode,
    resp: &Value,
) -> UsecaseResult<McpProbe> {
    let checked = OpencodeClient::check(status, "mcp_preflight");
    match checked {
        Ok(()) => Ok(mcp_uwuwu_probe(resp)),
        Err(err) => Err(mcp_http_context(err, resp)),
    }
}

/// Процентная кодировка query-компонента: unreserved (`A-Za-z0-9-._~`)
/// и `/` как есть (`/` — намеренное исключение: разделитель пути в
/// query легален, сохранять его читаемо), остальное — `%XX` от UTF-8
/// байтов. `location[directory]` из-за скобок и разделителей пути
/// руками не собрать надёжно.
pub(super) fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl OpencodeClient {
    pub(super) async fn mcp_preflight_op(&self, directory: &str) -> UsecaseResult<()> {
        self.poll_mcp_connected(directory).await?;
        // Актуализация снимка под текущую поверхность (#2658, ветка A):
        // connected-запись serve не различает свежесть каталога —
        // watermark локации сверяется с surface_hash сервера, stale →
        // connect-only re-init ДО создания сессии (без стора — пропуск,
        // прежняя status-only семантика #2519).
        self.mcp_surface_ensure(directory, false).await?;
        Ok(())
    }

    /// Опрос статуса `uwuwu` до connected в существующем бюджете
    /// (#2519): терминальный статус и исчерпанный бюджет —
    /// McpPreflight-hold; не-2xx — громкий Session (таблица решения 2).
    pub(super) async fn poll_mcp_connected(&self, directory: &str) -> UsecaseResult<()> {
        let started = Instant::now();
        loop {
            let url = format!("/mcp?location%5Bdirectory%5D={}", query_encode(directory));
            let (status, resp) = self.call(None, &url, reqwest::Method::GET, None).await?;
            let probe =
                classify_mcp_http(status, &resp).map_err(|e| with_mcp_directory(e, directory))?;
            let describe = |what: &str| {
                UsecaseError::McpPreflight(format!(
                    "uwuwu MCP {what} (server {}, directory {directory})",
                    self.base
                ))
            };
            match probe {
                McpProbe::Connected => return Ok(()),
                McpProbe::Terminal(s) => return Err(describe(&s)),
                McpProbe::Transient => {
                    if started.elapsed().as_millis() as u64 >= MCP_PREFLIGHT_BUDGET_MS {
                        return Err(describe("pending/absent дольше бюджета опроса"));
                    }
                    tokio::time::sleep(Duration::from_millis(MCP_PREFLIGHT_POLL_MS)).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp_with(status: &str) -> Value {
        json!({"data": [{"name": "uwuwu", "status": {"status": status}}]})
    }

    #[test]
    fn connected_entry_is_valid() {
        assert_eq!(
            mcp_uwuwu_probe(&resp_with("connected")),
            McpProbe::Connected
        );
    }

    #[test]
    fn needs_auth_is_terminal_not_hold_poll() {
        assert_eq!(
            mcp_uwuwu_probe(&resp_with("needs_auth")),
            McpProbe::Terminal("needs_auth".into())
        );
    }

    #[test]
    fn failed_and_disabled_are_terminal() {
        for s in ["failed", "disabled"] {
            assert_eq!(
                mcp_uwuwu_probe(&resp_with(s)),
                McpProbe::Terminal(s.into()),
                "{s} — терминальный статус пробы"
            );
        }
    }

    #[test]
    fn pending_is_transient() {
        assert_eq!(mcp_uwuwu_probe(&resp_with("pending")), McpProbe::Transient);
    }

    #[test]
    fn absent_entry_is_transient_initial_state() {
        // С0 (2.4.2): первая проба свежей директории — data пуст;
        // отсутствие записи — не терминальный отказ, а стартовая фаза.
        assert_eq!(mcp_uwuwu_probe(&json!({"data": []})), McpProbe::Transient);
        assert_eq!(
            mcp_uwuwu_probe(
                &json!({"data": [{"name": "other", "status": {"status": "connected"}}]})
            ),
            McpProbe::Transient
        );
        assert_eq!(mcp_uwuwu_probe(&json!(null)), McpProbe::Transient);
    }

    #[test]
    fn non_2xx_is_loud_session_not_preflight_hold() {
        // Таблица решения 2: отстающее устройство без ручки /mcp (404)
        // светится Session, а не молчит вечным McpPreflight single.
        for code in [401u16, 403, 404, 500] {
            let err = classify_mcp_http(
                reqwest::StatusCode::from_u16(code).unwrap(),
                &resp_with("connected"),
            )
            .unwrap_err();
            assert!(
                matches!(err, UsecaseError::Session(_)),
                "HTTP {code} — громкий Session, факт: {err}"
            );
            assert!(!err.is_mcp_preflight(), "HTTP {code} не hold-класс");
        }
    }

    #[test]
    fn query_encode_keeps_path_and_escapes_separators() {
        assert_eq!(query_encode("/tmp/a b/[x]"), "/tmp/a%20b/%5Bx%5D");
        assert_eq!(query_encode("/plain/path-1.2"), "/plain/path-1.2");
    }
}

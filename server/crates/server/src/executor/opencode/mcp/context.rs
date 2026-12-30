//! Контекст отказа пробы `GET /mcp` (uwuwu#3396): не-2xx ответ serve
//! несёт причину в теле (`_tag`, `message` — например
//! `LocationNotFoundError` для каталога, которого нет на исполнителе);
//! без тела и каталога отказ читается как «устройство без ручки /mcp».

use super::*;

/// Потолок тела ответа в тексте отказа: диагностика, не дамп.
const MCP_RESPONSE_CONTEXT_MAX: usize = 200;

/// Не-2xx проба с причиной из тела ответа: `_tag` и `message`.
pub(crate) fn mcp_http_context(err: UsecaseError, resp: &Value) -> UsecaseError {
    let UsecaseError::Session(message) = err else {
        return err;
    };
    let tag = resp["_tag"].as_str().unwrap_or("-");
    let body = resp["message"].as_str().unwrap_or("");
    let body: String = body.chars().take(MCP_RESPONSE_CONTEXT_MAX).collect();
    UsecaseError::Session(format!("{message}; response _tag={tag} message={body:?}"))
}

/// Каталог пробы в тексте отказа: какой `location[directory]` назвал
/// сервер.
pub(crate) fn with_mcp_directory(err: UsecaseError, directory: &str) -> UsecaseError {
    match err {
        UsecaseError::Session(message) => {
            UsecaseError::Session(format!("{message} (directory {directory})"))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::super::mcp::classify_mcp_http;
    use super::*;

    #[test]
    fn non_2xx_carries_response_tag_and_message() {
        // uwuwu#3396: 404 opencode 2.6.7 — это LocationNotFoundError,
        // а не «устройство без ручки /mcp».
        let resp = json!({
            "_tag": "LocationNotFoundError",
            "location": {"directory": "D:\\agents-env\\3394"},
            "message": "Location not found: D:\\agents-env\\3394"
        });
        let err = classify_mcp_http(reqwest::StatusCode::NOT_FOUND, &resp).unwrap_err();
        let UsecaseError::Session(text) = err else {
            panic!("404 — Session");
        };
        assert!(text.contains("HTTP 404"), "факт: {text}");
        assert!(text.contains("_tag=LocationNotFoundError"), "факт: {text}");
        assert!(
            text.contains("Location not found: D:\\\\agents-env\\\\3394"),
            "факт: {text}"
        );
        let err = with_mcp_directory(UsecaseError::Session(text), "D:/agents-env/3394");
        assert_eq!(
            err.to_string(),
            "session: mcp_preflight: HTTP 404 Not Found; response _tag=LocationNotFoundError \
             message=\"Location not found: D:\\\\agents-env\\\\3394\" (directory D:/agents-env/3394)"
        );
    }

    #[test]
    fn body_without_tag_still_reports_status() {
        let err =
            classify_mcp_http(reqwest::StatusCode::INTERNAL_SERVER_ERROR, &json!({})).unwrap_err();
        let text = err.to_string();
        assert!(
            text.starts_with("session: mcp_preflight: HTTP 500"),
            "факт: {text}"
        );
        assert!(text.contains("_tag=- message=\"\""), "факт: {text}");
    }

    #[test]
    fn non_session_error_is_untouched() {
        let err = with_mcp_directory(UsecaseError::McpPreflight("hold".into()), "/tmp/wd");
        assert!(matches!(err, UsecaseError::McpPreflight(_)));
    }
}

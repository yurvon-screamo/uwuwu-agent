use super::*;

/// HTTP-статус → liveness-вердикт (маппинг вынесен для тестов без сети).
pub fn liveness_of_status(status: reqwest::StatusCode) -> Liveness {
    if status.is_success() {
        Liveness::Alive
    } else if status.as_u16() == 404 || status.as_u16() == 400 {
        Liveness::Dead
    } else {
        Liveness::Unknown
    }
}

/// HTML-ответ = без-cookie заглушка гейта (Caddy @nologin рерайтит любой
/// путь в страницу «Войти», #1160): content-type text/html; при
/// отсутствии классифицирующего заголовка — doctype-снифф начала тела.
/// Детектор вызывается в call() — единственной точке парсинга — поэтому
/// накрывает всех потребителей трейта; HTML-ответ = отказ пробы (Err),
/// не «факт» о сессиях.
pub(crate) fn html_gate_response(content_type: Option<&str>, body: &str) -> bool {
    if content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html")) {
        return true;
    }
    // снифф — только когда заголовок не классифицировал ответ (middlebox
    // без content-type): иначе false positive на легитимный plain-text,
    // начинающийся с HTML-документа (Low ревью #1160; заглушка гейта
    // всегда несёт text/html — живая проба 18.11)
    if content_type.is_some() {
        return false;
    }
    let trimmed = body.trim_start();
    starts_with_ci(trimmed, b"<!doctype html") || starts_with_ci(trimmed, b"<html")
}

/// Регистронезависимый префикс первых байтов — без копии тела целиком
/// (Low ревью #1160: to_ascii_lowercase на каждом ответе — лишняя
/// аллокация больших страниц списка на каждом тике).
fn starts_with_ci(haystack: &str, needle: &[u8]) -> bool {
    let bytes = haystack.as_bytes();
    bytes.len() >= needle.len()
        && bytes[..needle.len()]
            .iter()
            .zip(needle)
            .all(|(b, n)| b.to_ascii_lowercase() == *n)
}

/// Класс транспортного отказа (#1980, срез 0): reqwest-строка
/// «error sending request for url» не различает обрыв установки соединения
/// и таймаут, поэтому класс уходит отдельным structured-полем.
pub(crate) fn transport_error_kind(error: &reqwest::Error) -> &'static str {
    if error.is_connect() {
        "connect"
    } else if error.is_timeout() {
        "timeout"
    } else if error.is_request() {
        "request"
    } else {
        "other"
    }
}

/// Последнее звено цепи cause — причина, которой нет в Display reqwest
/// (#1980): Connection timed out / Connection reset by peer и т. п.
pub(crate) fn transport_error_source(error: &reqwest::Error) -> String {
    let mut source = std::error::Error::source(error);
    let mut detail = String::new();
    while let Some(cause) = source {
        detail = cause.to_string();
        source = cause.source();
    }
    detail
}

impl OpencodeClient {
    pub(super) async fn liveness_op(&self, session: &str) -> Liveness {
        match self
            .call(
                None,
                &format!("/session/{session}"),
                reqwest::Method::GET,
                None,
            )
            .await
        {
            Ok((status, resp)) => {
                if status.is_success() {
                    self.session_docs
                        .lock()
                        .expect("session_docs")
                        .insert(session.to_string(), (Instant::now(), resp));
                }
                liveness_of_status(status)
            }
            Err(_) => Liveness::Unknown,
        }
    }
}

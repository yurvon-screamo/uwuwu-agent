//! Общие примитивы shell-цепочки пробы (#2708): один run_shell,
//! проверка рефа по SHA, счётчики и маркеры ошибок git.
//! Вынесено из sequence.rs под лимит размера; пользуются обе
//! попытки — локальная (sequence) и remote (remote).

use super::sequence::Attempt;
use crate::router::Gateway;

/// Один shell-зов: Err транспорта — ShellFailed, None (дедлайн
/// без завершённого сообщения) — ShellFailed с прежней причиной.
pub(super) async fn shell_text(
    gateway: &Gateway,
    session: &str,
    command: &str,
    deadline_ms: u64,
) -> Result<String, Attempt> {
    match gateway.run_shell(session, command, deadline_ms).await {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err(Attempt::ShellFailed(
            "probe shell produced no output before deadline".to_string(),
        )),
        Err(e) => Err(Attempt::ShellFailed(format!("probe shell failed: {e}"))),
    }
}

/// rev-parse --verify печатает SHA: непустой hex-токен — реф есть.
pub(super) fn ref_exists(text: &str) -> bool {
    let t = text.trim();
    t.len() >= 7 && t.chars().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn parse_count(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok()
}

/// Маркеры настоящего провала git в выводе (fatal/403/нет бинаря);
/// SSH host-key warning и прочий шум сюда не попадают.
pub(super) fn output_has_error_markers(text: &str) -> bool {
    let low = text.to_lowercase();
    low.contains("fatal")
        || low.contains("error:")
        || low.contains("not recognized")
        || low.contains("failed to")
}

/// ls-remote печатает «<sha>\t<ref>»: первый токен — hex-SHA.
pub(super) fn ls_has_sha(text: &str) -> bool {
    match text.split_whitespace().next() {
        Some(tok) => tok.len() >= 7 && tok.chars().all(|c| c.is_ascii_hexdigit()),
        None => false,
    }
}

//! Гейт формы записи цитат (uwuwu#3145, NFT-1 uwuwu#2243): тулы записи
//! дока отказывают, когда маркер «дословно» стоит рядом с комментным
//! источником («комментарий», «коммент», «по записи»). Текст о самом
//! правке вне кода проходит только с явным `confirm_verbatim: true`.

use serde_json::Value;
use uwuwu_usecase::verbatim_form::verbatim_marker_hits;

/// Не более стольких мест в отказе.
const MAX_LISTED: usize = 5;

/// Проверка текста перед записью: `Ok(false)` — нарушений нет, `Ok(true)` —
/// нарушения подтверждены явно (квитанция обязана это назвать), `Err` —
/// отказ до записи.
pub(super) fn check(args: &Value, text: &str) -> Result<bool, String> {
    let hits = verbatim_marker_hits(text);
    if hits.is_empty() {
        return Ok(false);
    }
    let confirmed = args
        .get("confirm_verbatim")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if confirmed {
        return Ok(true);
    }
    let mut listed: Vec<String> = hits.iter().take(MAX_LISTED).cloned().collect();
    let hidden = hits.len().saturating_sub(listed.len());
    if hidden > 0 {
        listed.push(format!("… and {hidden} more"));
    }
    Err(format!(
        "refused: verbatim-form — «дословно» next to a comment source (NFT-1, uwuwu#2243): {}; \
         the «дословно» marker belongs only to a session dump slice; a record from a task \
         body or comment carries «по записи» with its address (проект#номер, коммент id); \
         text about the rule itself goes with confirm_verbatim: true; nothing was written",
        listed.join(" | ")
    ))
}

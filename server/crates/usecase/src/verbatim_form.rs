//! Форма записи цитат (NFT-1 uwuwu#2243; серверный гейт uwuwu#3145):
//! маркер «дословно» принадлежит только срезу дампа; запись из тела или
//! комментария задачи несёт «по записи» с адресом. Предикат чистый,
//! отказ и подтверждение — серверный тул записи дока.

/// Окно соседства маркера и комментного источника, знаков.
pub const NEAR_CHARS: usize = 80;

/// Источники-признаки записи не из дампа.
const COMMENT_SOURCES: [&str; 3] = ["комментари", "коммент", "по записи"];

/// Места, где маркер «дословно» стоит рядом с комментным источником:
/// `line N: <фрагмент>` по одной строке текста. Фенсы (```), строки
/// кода с отступа в 4 пробела и inline-спаны в бэктиках не проверяются:
/// текст о самом правиле приводит форму как пример.
pub fn verbatim_marker_hits(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.starts_with("    ") {
            continue;
        }
        let low = strip_code_spans(line).to_lowercase();
        let chars: Vec<char> = low.chars().collect();
        for (at, _) in low.match_indices("дословн") {
            let ci = low[..at].chars().count();
            let lo = ci.saturating_sub(NEAR_CHARS);
            let hi = (ci + NEAR_CHARS).min(chars.len());
            let near: String = chars[lo..hi].iter().collect();
            if COMMENT_SOURCES.iter().any(|s| near.contains(s)) {
                out.push(format!("line {}: {}", i + 1, line.trim()));
                break;
            }
        }
    }
    out
}

/// Строка без inline-спанов `…` (одиночные бэктики, попарно).
fn strip_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_span = false;
    for c in line.chars() {
        match c {
            '`' => in_span = !in_span,
            _ if !in_span => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_near_comment_source_is_a_hit() {
        let hits = verbatim_marker_hits(
            "текст\n- Слово владельца (дословно, комментарий 10664 задачи #3007): «…»\n",
        );
        assert_eq!(hits.len(), 1);
        assert!(hits[0].starts_with("line 2: "));
        assert_eq!(
            verbatim_marker_hits("(дословно «Вариант 1» (коммент 10687))").len(),
            1
        );
        assert_eq!(verbatim_marker_hits("дословно, по записи").len(), 1);
        assert_eq!(
            verbatim_marker_hits("дословная цитата перенабрана (коммент 12)").len(),
            1,
            "«дословная» — тот же маркер"
        );
    }

    #[test]
    fn dump_slice_and_card_record_pass() {
        assert!(verbatim_marker_hits("(дословно, дамп `ses_x`, 2026-12-27T15:14:38Z)").is_empty());
        assert!(verbatim_marker_hits("(по записи: uwuwu#3007, коммент 10664)").is_empty());
        assert!(verbatim_marker_hits("дословно\n\nкомментарий через абзац").is_empty());
    }

    #[test]
    fn far_source_is_not_near() {
        let long = format!("дословно {} комментарий", "x".repeat(NEAR_CHARS + 1));
        assert!(verbatim_marker_hits(&long).is_empty());
        let near = format!("дословно {} комментарий", "x".repeat(NEAR_CHARS - 20));
        assert_eq!(verbatim_marker_hits(&near).len(), 1);
    }

    #[test]
    fn text_about_the_rule_is_exempt() {
        let md = "```\nдословно, комментарий — пример\n```\n\n    дословно (коммент) — код\n\nмаркер `дословно (коммент)` в спане\n";
        assert!(verbatim_marker_hits(md).is_empty());
        assert_eq!(
            verbatim_marker_hits("правило: «дословно» с «по записи» — вне спана").len(),
            1,
            "вне кода текст о правиле ловится: лечится подтверждением"
        );
    }
}

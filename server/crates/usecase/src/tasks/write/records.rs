use super::*;
use std::collections::BTreeSet;

/// Гард потерянных записей требований (#3112, NFT-1): таблица US/UC/NFT
/// в теле — единственный носитель записей до переноса в Design Spec
/// (AGENTS.md «Project documentation»). Полная замена тела на Design
/// срезала US-1..3/UC-1..2 при росте тела в четыре раза — shrink-гард
/// судит только размер. Здесь судится состав ID: были в прежнем теле,
/// нет в новом — отказ с перечнем; осознанное снятие (записи перенесены
/// в спеку) — confirm: true.
///
/// ID записи: префикс US/UC/NFT, дефис, цифры (латинские, большие);
/// и число; локальные `UC-182` попадают. Регистр, кириллица и суффиксы
/// после числа (`NFT-С1`, `STATUS-1`, `XUS-1`) — не ID.

/// ID записей тела, отсортированные.
pub(crate) fn record_ids(body: &str) -> BTreeSet<String> {
    const PREFIXES: [&str; 3] = ["US-", "UC-", "NFT-"];
    let bytes = body.as_bytes();
    let mut ids = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &body[i..];
        let Some(prefix) = PREFIXES.iter().find(|p| rest.starts_with(**p)) else {
            let step = body[i..].chars().next().map_or(1, char::len_utf8);
            i += step;
            continue;
        };
        let start = i;
        let after = i + prefix.len();
        let digits = body[after..].bytes().take_while(u8::is_ascii_digit).count();
        let word_before = start > 0
            && body[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let boundary = body[after + digits..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_alphanumeric());
        if digits > 0 && boundary && !word_before {
            ids.insert(body[start..after + digits].to_string());
        }
        let step = body[after + digits..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        i = after + digits + step;
    }
    ids
}

/// Ок — гард молчит (потерь нет) либо снят confirm; Err — отказ с
/// перечнем потерянных ID и рецептом.
pub(crate) fn records_lost_guard(
    number: u64,
    was: &str,
    now: &str,
    confirm: bool,
) -> UsecaseResult<()> {
    let lost: Vec<String> = record_ids(was)
        .difference(&record_ids(now))
        .cloned()
        .collect();
    if lost.is_empty() || confirm {
        return Ok(());
    }
    Err(UsecaseError::Board(format!(
        "write of #{number} refused (#3112): requirement records of the body would be lost — \\
         {} — the body is their only carrier until the dreamer moves them into the Design \\
         Spec; carry the records table into the new body as is; records already moved to \\
         the spec — repeat with confirm: true",
        lost.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(body: &str) -> Vec<String> {
        record_ids(body).into_iter().collect()
    }

    #[test]
    fn record_ids_prefix_digits_and_boundaries() {
        assert_eq!(
            ids("| US-1 | UC-1 | NFT-С1 (#3212) | UC-182 |"),
            ["UC-1".to_string(), "UC-182".to_string(), "US-1".to_string()]
        );
    }

    #[test]
    fn record_ids_ignore_non_records() {
        assert!(ids("ADR-009, uwuwu#3112, STATUS-1, XUS-1, US-x, us-1, FOCUS-2").is_empty());
    }

    #[test]
    fn guard_refuses_on_lost_ids_and_passes_with_confirm() {
        let was = "| US-1 | x |\n| UC-2 | y |\n| NFT-1 | z |\n";
        assert!(
            records_lost_guard(1, was, "| US-1 | x |\n| UC-2 | b |\n| NFT-1 | z |", false).is_ok()
        );
        assert!(records_lost_guard(1, was, &format!("{was}\n| US-3 | added |"), false).is_ok());
        let err = records_lost_guard(1, was, "## План\nрастущее тело", false).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("#3112") && text.contains("NFT-1, UC-2, US-1"),
            "{text}"
        );
        assert!(records_lost_guard(1, was, "## План", true).is_ok());
        assert!(records_lost_guard(1, "без записей", "короче", false).is_ok());
    }
}

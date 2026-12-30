//! Рабочий список промпта пары (uwuwu#3258).

/// Рабочий список промпта пары: строки «- #N» первого блока после заголовка
/// секции; контекстные списки (одобренные, запаркованные) не парсятся.
pub(super) fn fast_pair_rows(prompt: &str, header: &str) -> Vec<u64> {
    let rest = prompt.split_once(header).map(|(_, r)| r).unwrap_or("");
    let after_header = rest.split_once('\n').map(|(_, r)| r).unwrap_or("");
    after_header
        .lines()
        .take_while(|l| l.starts_with("- #"))
        .filter_map(|l| {
            l.trim()
                .strip_prefix("- #")?
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

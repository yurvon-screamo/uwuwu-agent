//! Append-конкатенация вики: одна реализация для прод-писателя и мок-хаба.
//! Расхождение дубля с продом маскирует разницу в формате append —
//! правила дописывания живут здесь, а не в каждой реализации порта.

use uwuwu_usecase::atx_heading_level;
use uwuwu_usecase::fm_guard::{self, AppendFm};

/// Тело дока сохраняется целиком, блок — в конец (гард «append не режет
/// тело», инцидент #1353). Блок с ведущим ATX-заголовком отделяется ровно
/// одной пустой строкой, иначе заголовок слипается с последней строкой дока
/// (наблюдал 05.12.2026). Блок с ведущим `\n` предикатом заголовком не
/// считается: разделитель уже есть в блоке, добавлять нечего. Списки,
/// таблицы и обычные строки разделителя не получают.
/// #2154: перед конкатенацией fm-шапка проходит ту же логику освежения
/// `lastmod`, что и ветка Carried `docs_write`; исход ветки возвращается
/// квитанции тула. Чистая функция — одна реализация для прода и мок-хаба.
pub(crate) fn append_to(mut current: String, line: &str, now: &str) -> (String, AppendFm) {
    let (stamped, fm) = fm_guard::stamp_lastmod(&current, now);
    current = stamped;
    if !current.ends_with('\n') {
        current.push('\n');
    }
    if atx_heading_level(line).is_some() && !current.ends_with("\n\n") {
        current.push('\n');
    }
    current.push_str(line);
    current.push('\n');
    (current, fm)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-07T09:28:00+09:00";

    /// Гард «append не режет тело» (#1353): fm и многострочное тело
    /// сохраняются, строка дописывается в конец.
    #[test]
    fn append_keeps_fm_and_body() {
        let doc = "---\ntitle: Опыт\ndate: 2026-11-19\n---\n\n# Опыт\n\n## Форензика\nтело\n";
        let (next, fm) = append_to(doc.to_string(), "строка B", NOW);
        assert_eq!(fm, AppendFm::Refreshed);
        assert!(next.starts_with("---\ntitle: Опыт"), "fm потерян: {next}");
        assert!(next.contains("## Форензика\nтело"), "тело потеряно: {next}");
        assert!(
            next.ends_with("тело\nстрока B\n"),
            "строка не в конце: {next}"
        );
    }

    /// #2154: append-путь освежает lastmod, не переформатируя тело.
    #[test]
    fn append_refreshes_lastmod_without_touching_body_bytes() {
        let doc =
            "---\ntitle: Журнал\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\n# Журнал\n\nзапись\n";
        let (next, fm) = append_to(doc.to_string(), "вторая запись", NOW);
        assert_eq!(fm, AppendFm::Refreshed);
        assert_eq!(
            next,
            format!(
                "---\ntitle: Журнал\nlastmod: {NOW}\n---\n\n# Журнал\n\nзапись\nвторая запись\n"
            )
        );
    }

    #[test]
    fn append_joins_unterminated_tail_with_newline() {
        let (next, fm) = append_to("без переноса".into(), "B", NOW);
        assert_eq!(fm, AppendFm::NoHeader);
        assert_eq!(next, "без переноса\nB\n");
    }

    /// Инцидент 05.12.2026: заголовок, дописанный после пункта списка,
    /// стоял вплотную к списку и не начинал новый раздел.
    #[test]
    fn append_separates_heading_from_previous_list_item() {
        let doc = "## Старый раздел\n\n- пункт\n";
        let (next, _) = append_to(doc.to_string(), "## Новый раздел", NOW);
        assert_eq!(next, "## Старый раздел\n\n- пункт\n\n## Новый раздел\n");
    }

    #[test]
    fn append_keeps_list_items_contiguous() {
        let (next, _) = append_to("- первый\n".into(), "- второй", NOW);
        assert_eq!(next, "- первый\n- второй\n");
    }

    #[test]
    fn append_keeps_table_rows_contiguous() {
        let (next, _) = append_to("| a | b |\n".into(), "| c | d |", NOW);
        assert_eq!(next, "| a | b |\n| c | d |\n");
    }

    #[test]
    fn append_does_not_double_blank_line_before_heading() {
        let (next, _) = append_to("текст\n\n".into(), "## Раздел", NOW);
        assert_eq!(next, "текст\n\n## Раздел\n");
    }

    /// Обход, которым пользовались до фикса: ведущий перенос в аргументе
    /// уже даёт разделитель — фикс не должен задваивать его.
    #[test]
    fn append_keeps_single_blank_when_block_starts_with_newline() {
        let (next, _) = append_to("текст\n".into(), "\n## Раздел", NOW);
        assert_eq!(next, "текст\n\n## Раздел\n");
    }

    /// #2332: многострочный блок пишется дословно — разделитель только
    /// на стыке (ведущий заголовок отделён пустой строкой), внутренние
    /// строки и fence пустых строк между собой не получают.
    #[test]
    fn append_multiline_block_with_fence_is_verbatim() {
        let doc = "## Старый раздел\n\n- пункт\n";
        let block = "## Новый раздел\n\nабзац\n\n```rust\nfn x() {}\n\n- внутри fence\n```";
        let (next, _) = append_to(doc.to_string(), block, NOW);
        assert_eq!(
            next,
            "## Старый раздел\n\n- пункт\n\n## Новый раздел\n\nабзац\n\n```rust\nfn x() {}\n\n- внутри fence\n```\n"
        );
    }

    /// #2332: блок с завершающим переносом получает ещё один завершающий
    /// `\n` — зафиксированное действующее поведение, не нормализация.
    #[test]
    fn append_block_with_trailing_newline_gets_blank_line() {
        let (next, _) = append_to("текст\n".into(), "строка B\nстрока C\n", NOW);
        assert_eq!(next, "текст\nстрока B\nстрока C\n\n");
    }

    /// #2332: многострочный блок после неоконченной последней строки
    /// дока достраивает стык одним переносом, как одна строка.
    #[test]
    fn append_multiline_block_after_unterminated_tail() {
        let (next, _) = append_to("без переноса".into(), "строка B\nстрока C", NOW);
        assert_eq!(next, "без переноса\nстрока B\nстрока C\n");
    }

    /// #2332 (Low-1 план-ревью): CRLF внутри блока не нормализуются;
    /// блок с завершающим CRLF получает хвост CRLF плюс добавленный LF.
    #[test]
    fn append_keeps_crlf_inside_block_verbatim() {
        let (next, _) = append_to("текст\n".into(), "строка B\r\nстрока C\r\n", NOW);
        assert_eq!(next, "текст\nстрока B\r\nстрока C\r\n\n");
    }
}

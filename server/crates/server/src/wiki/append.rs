//! Append-конкатенация вики: одна реализация для прод-писателя и мок-хаба.
//! Расхождение дубля с продом маскирует разницу в формате append —
//! правила дописывания живут здесь, а не в каждой реализации порта.

use uwuwu_usecase::atx_heading_level;

/// Тело дока сохраняется целиком, блок — в конец (гард «append не режет
/// тело», инцидент #1353). Блок с ведущим ATX-заголовком отделяется ровно
/// одной пустой строкой, иначе заголовок слипается с последней строкой дока
/// (наблюдал 05.12.2026). Блок с ведущим `\n` предикатом заголовком не
/// считается: разделитель уже есть в блоке, добавлять нечего. Списки,
/// таблицы и обычные строки разделителя не получают. Чистая функция —
/// юнит-фикстура «док с fm и многострочным телом».
pub(crate) fn append_to(mut current: String, line: &str) -> String {
    if !current.ends_with('\n') {
        current.push('\n');
    }
    if atx_heading_level(line).is_some() && !current.ends_with("\n\n") {
        current.push('\n');
    }
    current.push_str(line);
    current.push('\n');
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Гард «append не режет тело» (#1353): fm и многострочное тело
    /// сохраняются, строка дописывается в конец.
    #[test]
    fn append_keeps_fm_and_body() {
        let doc = "---\ntitle: Опыт\ndate: 2026-11-19\n---\n\n# Опыт\n\n## Форензика\nтело\n";
        let next = append_to(doc.to_string(), "строка B");
        assert!(next.starts_with("---\ntitle: Опыт"), "fm потерян: {next}");
        assert!(next.contains("## Форензика\nтело"), "тело потеряно: {next}");
        assert!(
            next.ends_with("тело\nстрока B\n"),
            "строка не в конце: {next}"
        );
    }

    #[test]
    fn append_joins_unterminated_tail_with_newline() {
        assert_eq!(append_to("без переноса".into(), "B"), "без переноса\nB\n");
    }

    /// Инцидент 05.12.2026: заголовок, дописанный после пункта списка,
    /// стоял вплотную к списку и не начинал новый раздел.
    #[test]
    fn append_separates_heading_from_previous_list_item() {
        let doc = "## Старый раздел\n\n- пункт\n";
        let next = append_to(doc.to_string(), "## Новый раздел");
        assert_eq!(next, "## Старый раздел\n\n- пункт\n\n## Новый раздел\n");
    }

    #[test]
    fn append_keeps_list_items_contiguous() {
        let next = append_to("- первый\n".into(), "- второй");
        assert_eq!(next, "- первый\n- второй\n");
    }

    #[test]
    fn append_keeps_table_rows_contiguous() {
        let next = append_to("| a | b |\n".into(), "| c | d |");
        assert_eq!(next, "| a | b |\n| c | d |\n");
    }

    #[test]
    fn append_does_not_double_blank_line_before_heading() {
        let next = append_to("текст\n\n".into(), "## Раздел");
        assert_eq!(next, "текст\n\n## Раздел\n");
    }

    /// Обход, которым пользовались до фикса: ведущий перенос в аргументе
    /// уже даёт разделитель — фикс не должен задваивать его.
    #[test]
    fn append_keeps_single_blank_when_block_starts_with_newline() {
        let next = append_to("текст\n".into(), "\n## Раздел");
        assert_eq!(next, "текст\n\n## Раздел\n");
    }
}

//! Форматирование дат вики-DTO для веб-UI (#2508, S9/S8).

/// Формат «даты обновления» документа для UI: DD.MM HH:MM в
/// фиксированном смещении UTC+9. RFC3339 со смещением
/// пересчитывается в UTC+9; наивные значения трактуются как UTC.
/// Пустое/непарсимое — без изменений (UI показывает как есть).
pub(crate) fn format_updated_ru(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    // UTC+9 наивной арифметикой: смещение константно, недостижимые
    // ветки FixedOffset не нужны и expect в проде не нужен.
    let shift = |naive: chrono::NaiveDateTime| {
        naive
            .checked_add_signed(chrono::Duration::hours(9))
            .map(|n| n.format("%d.%m %H:%M").to_string())
    };
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        if let Some(s) = shift(dt.naive_utc()) {
            return s;
        }
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw, fmt) {
            if let Some(s) = shift(naive) {
                return s;
            }
        }
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return date.format("%d.%m").to_string();
    }
    raw.to_string()
}

use super::*;

/// Меры гарда сжатия: объёмы было/стало по телу и по секции + флаг
/// осознанного преодоления (#1409/#1572).
pub(crate) struct ShrinkMeasures {
    pub(super) body_was: usize,
    pub(super) body_now: usize,
    pub(super) section_was: usize,
    pub(super) section_now: usize,
    pub(super) confirm: bool,
}

/// Гард радикального сжатия (#1409-класс, #1572 срез 3): Err — громкий
/// отказ с длинами было→стало и рецептом; Ok(true) — осознанное
/// сокращение проведено (confirm); Ok(false) — гард молчит (дельта в
/// норме, либо плечи не сработали: секция ниже пола, append). Причина
/// отказа называет фактическое плечо (ревью #1572 Low): правило тела и
/// правило 1 KiB-секции — разные правила, текст не путает.
pub(crate) fn shrink_guard(section: &str, number: u64, m: ShrinkMeasures) -> UsecaseResult<bool> {
    let body_shrunk = radical_shrink(m.body_was, m.body_now);
    let section_shrunk =
        m.section_was >= section_guard_floor() && radical_shrink(m.section_was, m.section_now);
    if !body_shrunk && !section_shrunk {
        return Ok(false);
    }
    if m.confirm {
        return Ok(true);
    }
    let reason = match (body_shrunk, section_shrunk) {
        (true, true) => {
            "the body lost a third of its size and a 1 KiB+ section was cut by \
                         70%+"
        }
        (true, false) => "the body lost a third of its size",
        (false, true) => "a 1 KiB+ section was cut by 70%+",
        (false, false) => unreachable!("заход в отказ без сработавшего плеча"),
    };
    Err(UsecaseError::Board(format!(
        "section edit «{section}» of #{number} refused: radical shrink ({reason}) — \
         body {} → {} bytes, section {} → {} bytes; check the content, deliberate shrink — \
         repeat with confirm: true",
        m.body_was, m.body_now, m.section_was, m.section_now
    )))
}

/// Порог радикального сжатия (#1409, развилка А): новое < 70% старого —
/// разовая секционная дельта не должна срезать треть носителя (инстанс
/// #1277: −40%); целочисленная арифметика вместо плавающей.
pub(crate) fn radical_shrink(old: usize, new: usize) -> bool {
    new * 10 < old * 7
}

/// Пол секции для секционного плеча гарда сжатия (#1572 срез 3): секции
/// меньше пола полностью редактируемы без confirm — короткая секция не
/// несёт потерь data-loss-класса, чистое соотношение стреляло бы по
/// каждой правке однострочника. Тело-плечо без пола: срез трети носителя
/// подозрителен при любом размере (одна константа #1409).
/// Значение — `[api] section_guard_floor` (uwuwu#1726).
pub(crate) fn section_guard_floor() -> usize {
    crate::runtime_values::section_guard_floor()
}

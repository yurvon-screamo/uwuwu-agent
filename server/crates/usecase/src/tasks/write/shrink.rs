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

/// Гард радикального сжатия полного пути (#2624, класс #2288/#2532/#2522):
/// телесное плечо мерами полного тела — `body_was` длина текущего
/// носителя, `body_now` длина эффективного контента после стрипа.
/// Текст называет полную запись, а не секцию; секционный отказ выше
/// байт-в-байт неизменен (один судья на путь). Ok(true) — осознанное
/// сокращение проведено через confirm; явная очистка сюда не доходит.
pub(crate) fn body_shrink_guard(
    number: u64,
    body_was: usize,
    body_now: usize,
    confirm: bool,
) -> UsecaseResult<bool> {
    if !radical_shrink(body_was, body_now) {
        return Ok(false);
    }
    if confirm {
        return Ok(true);
    }
    Err(UsecaseError::Board(format!(
        "full body write of #{number} refused: radical shrink (the body lost a third \
         of its size) — body {body_was} → {body_now} bytes; check the content, \
         deliberate shrink — repeat with confirm: true"
    )))
}

impl TaskWriteUseCase {
    /// Плечо записей требований (#3112) судится тем же чтением.
    /// Мера «было» полного пути (#2624): одно чтение носителя; явная
    /// очистка меру не платит. Носитель не читается — гард слеп (warn,
    /// след в логе), судит доставка: её Blind-ветка отдаст
    /// непроверенную квитанцию (ADR-093), громкий отказ на чтении меры
    /// убил бы этот контракт.
    pub(super) async fn full_body_shrink_confirmed(
        &self,
        board: &str,
        number: u64,
        clean: &str,
        explicit_clear: bool,
        confirm: bool,
    ) -> UsecaseResult<bool> {
        match self.board.read_issue(board, number).await {
            // Явная очистка (#3112, ревью раунд 2): shrink не судит, потеря
            // записей требований судится и для пустого тела.
            Ok(current) if explicit_clear => {
                records_lost_guard(number, &current.body, "", confirm).map(|_| false)
            }
            Ok(current) => {
                // Тот же рид судит потерю записей требований (#3112).
                records_lost_guard(number, &current.body, clean, confirm)?;
                body_shrink_guard(number, current.body.len(), clean.len(), confirm)
            }
            Err(e) => {
                // слепота гарда — громкая, как слепота доставки: след обязан
                // остаться, даже если доставка потом подтвердилась (Low ревью)
                tracing::warn!(
                    event = "write.shrink_guard_blind",
                    kind = "body",
                    number,
                    "Чтение меры сжатия не удалось — гард полного пути не судил запись: {e}"
                );
                Ok(false)
            }
        }
    }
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

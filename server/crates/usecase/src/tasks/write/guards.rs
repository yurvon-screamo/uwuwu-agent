use super::*;

/// Чтение current для канон-гарда edit(): кеш-вид (wt/items — fast
/// path, fresh-рид не оплачен) или свежий носитель (рид уже
/// выполнен: идемпотентная ветка #1437, нечитаемый кеш-вид —
/// Low дельта-раунда #1615). Различие несёт квоту гарда: Fresh не
/// доплачивает повторный GraphQL-рид на отказной ветке.
pub(crate) enum GuardView {
    /// кеш-вид носителя; может отстать от носителя (REST items-индекс
    /// пере-фетчится в wt-окне и при лаге листа несёт до-записный
    /// статус минуты — инстанс #1612)
    Cached(Status),
    /// свежий носитель; повторная fresh-сверка не нужна
    Fresh(Status),
}

/// Option<Status> с носителя → верифицируемый current гарда: строки
/// нет и значение непарсящееся — громкие отказы (контракт #1235/#1236),
/// запись без верифицированного current запрещена. Оба чтения гарда —
/// wt и свежее (#1437) — отвечают одной семантикой.
pub(crate) fn verifiable_current(
    board: &str,
    number: u64,
    status: Option<Status>,
) -> UsecaseResult<Status> {
    match status {
        None => Err(UsecaseError::Board(format!(
            "row #{number} is not on board «{board}» (no status on the carrier)"
        ))),
        Some(Status::Empty) => Err(UsecaseError::Board(format!(
            "the carrier status of #{number} is unreadable — writing without a verified \
             current is forbidden (the class of the triaged bug #1235), owner's triage"
        ))),
        Some(current) => Ok(current),
    }
}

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

impl TaskWriteUseCase {
    /// Чтение current для канон-гарда edit(): wt-чтение носителя (свежее
    /// против снапшота, #1235). Идемпотентная переустановка (current ==
    /// target) доверяет только свежему носителю (#1437, симптом 2) —
    /// стейл-писец (повтор старого вердикта пробуждённой сессией)
    /// разваливается на fresh-риде. Нечитаемый кеш-вид (строки нет в
    /// лагающем REST-листе — свежесозданная строка, или поле пусто)
    /// различается fresh-ридом: носитель читается — ребро идёт по нему,
    /// отказ по читаемости честен (Low дельта-раунда #1615: прежний
    /// «row #N is not on board» винил носитель за кеш-миссу). Кеш-вид,
    /// отличный от цели, возвращается как Cached — свежую сверку на
    /// отказной ветке делает guard_canon. Громкие отказы None/Empty —
    /// только при подтверждённом fresh (verifiable_current,
    /// контракт #1235/#1236).
    pub(super) async fn guard_current(
        &self,
        board: &str,
        number: u64,
        target: Status,
    ) -> UsecaseResult<GuardView> {
        let cached = match self.board.row_status(board, number).await? {
            Some(s) if s != Status::Empty => s,
            _ => {
                return Ok(GuardView::Fresh(verifiable_current(
                    board,
                    number,
                    self.board.fresh_row_status(board, number).await?,
                )?));
            }
        };
        if cached != target {
            return Ok(GuardView::Cached(cached));
        }
        Ok(GuardView::Fresh(verifiable_current(
            board,
            number,
            self.board.fresh_row_status(board, number).await?,
        )?))
    }

    /// Гейт полноты обязательных полей на выходе из Analys (#1280).
    /// Эффективное значение = патч, иначе носитель (одно-вызовное
    /// «заполни и перейди» легально); мусорный приоритет (не
    /// high/medium/low) = пустота — не явное решение. Отказ с перечнем
    /// возвращает строку на дозаполнение: не стоп-кран, владельца
    /// не спрашивает (ADR-074).
    pub(super) async fn ensure_analys_exit_complete(
        &self,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        // патч несёт оба значения и приоритет распознан — носитель не
        // читается: результат гейта известен, GitHub round-trip не нужен
        // (Low ревью #1280). Мусорный патч-приоритет ранний выход не
        // получает — идёт через общую ветку и отклоняется как пустота
        // (Common ревью-раунда 2: семантика гейта не зависит от формы
        // вызова; иначе «urgent» с automerge просачивался бы на носитель,
        // CUP ранжировал бы его ниже low)
        if let (Some(raw), Some(_)) = (patch.priority.as_deref(), patch.automerge) {
            if naming::parse_priority(raw) != uwuwu_domain::Priority::Empty {
                return Ok(());
            }
        }
        let carrier = self.fields.load(number).await?;
        let priority = match patch.priority.as_deref() {
            Some(raw) => naming::parse_priority(raw),
            None => carrier
                .get(naming::F_PRIORITY)
                .map(|raw| naming::parse_priority(raw))
                .unwrap_or(uwuwu_domain::Priority::Empty),
        };
        let mut empty: Vec<&str> = Vec::new();
        if priority == uwuwu_domain::Priority::Empty {
            empty.push(naming::F_PRIORITY);
        }
        let automerge_explicit =
            patch.automerge.is_some() || carrier.contains_key(naming::F_AUTOMERGE);
        if !automerge_explicit {
            empty.push(naming::F_AUTOMERGE);
        }
        if empty.is_empty() {
            return Ok(());
        }
        Err(UsecaseError::Board(format!(
            "Analys exit #{number}: required fields not set — {}; \
             fill them in (task_edit priority / automerge) and retry the transition",
            empty.join(", ")
        )))
    }
}

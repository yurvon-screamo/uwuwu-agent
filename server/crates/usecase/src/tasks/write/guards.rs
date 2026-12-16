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

/// Триггер свежего чтения носителя в ветке Cached канон-гарда (#2325,
/// вариант А): ответ владельца передан (непуст после trim) ИЛИ цель
/// owner-word-способна — возврат из Needs attention в стадию-источник
/// (`can_resume_after_answer`; подъём драфта в Todo отменён #2608,
/// Draft→Analys — база). Чистый предикат
/// вынесен из `guard_canon`, чтобы не наращивать ветвления в самой
/// нагруженной функции файла (qlty function-complexity, ревью #2325).
pub(super) fn owner_word_fresh_trigger(to: Status, owner_answer: Option<&str>) -> bool {
    let answered = owner_answer.is_some_and(|answer| !answer.trim().is_empty());
    answered || uwuwu_domain::Status::can_resume_after_answer(to)
}

/// Событие отставания кеш-вида гарда (#1615/#2325): только при реальном
/// расхождении свежего носителя и кеша — совпавший owner-word переход
/// платит рид молча, иначе сигнал класса #1612 утонет в шуме.
pub(super) fn warn_guard_stale_cache(number: u64, cached: Status, fresh: Status) {
    if fresh != cached {
        tracing::warn!(
            event = "board.guard_stale_cache",
            number,
            cached = %naming::status_name(cached),
            fresh = %naming::status_name(fresh),
            "Кеш-вид гарда отстал от носителя — переход проведён по свежему чтению (#1615/#2325)"
        );
    }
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
    /// отказной ветке и на owner-word триггере (#2325) делает guard_canon.
    /// Громкие отказы None/Empty —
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

/// Вердикт канона по верифицированному current: Some(answer_used) —
/// переход легален (answer_used — ответ владельца понадобился и
/// использован для ребра), None — запрещён. Судья один — домен
/// (`can_transition_with_answer` с prev, #2608); usecase только
/// считает факт использования ответа для квитанции (#1619).
pub(super) fn canon_verdict(
    current: Status,
    to: Status,
    direct: bool,
    depth: Depth,
    owner_answer: Option<&str>,
    prev: Option<Status>,
) -> Option<bool> {
    if !uwuwu_domain::Status::can_transition_with_answer(
        current,
        to,
        direct,
        depth,
        owner_answer,
        prev,
    ) {
        return None;
    }
    let answered = owner_answer.is_some_and(|a| !a.trim().is_empty());
    let used = answered
        && (uwuwu_domain::Status::reason_required(current, to, prev)
            || (to == Status::Deleted && uwuwu_domain::Status::can_delete(current, true)));
    Some(used)
}

/// Маркер отказа гарда закрытия (#2497) в тексте ошибки: REST-хендлеры
/// адаптера по нему маппят отказ в 400 (рецепт), не в 500 (транспорт) —
/// зеркало `REVIEW_REFUSAL_MARK` адаптера (#2482).
pub(crate) const CLOSE_REFUSAL_MARK: &str = uwuwu_domain::CLOSE_REFUSAL_MARK;

/// Чистый предикат гарда молчаливого закрытия (#2497, UC-1): строка
/// без PR-ячейки, без Branch и с пустым результатом (секция «Итог»)
/// молча в Done не закрывается. Легальные исходы прежние: заполненная
/// PR-ячейка или результат, явное отклонение (`not_planned`) либо
/// непустая причина закрытия (UI-модалка владельца). Повторное
/// закрытие уже Done строки не судится (идемпотентность close).
/// Проба и предикат гарда молчаливого закрытия живут в домене
/// (#2608): адаптер и usecase судят один `silent_close_refused`.
pub(super) use uwuwu_domain::SilentCloseProbe;

pub(super) fn silent_close_refused(probe: SilentCloseProbe) -> bool {
    uwuwu_domain::Status::silent_close_refused(probe)
}

/// Текст отказа гарда закрытия (#2497) с рецептом трёх легальных путей.
pub(super) fn close_refusal_text(number: u64) -> String {
    format!(
        "close #{number} refused ({CLOSE_REFUSAL_MARK}): the row has an empty PR cell, \
         an empty Branch and an empty result — silent Done of a row that never reached \
         development is the loss pattern of #2379/#2407/#2462; fill the result \
         (Итог section) or the PR cell/branch and retry, or close explicitly as \
         rejected (task_close not_planned: true, with a reason comment; \
         UI: Close with a reason)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use uwuwu_domain::Status as S;

    /// #2497 UC-1: молчаливое Done пустой pre-dev строки запрещено;
    /// легальные исходы — PR-ячейка, ветка, результат, явное
    /// отклонение, причина UI и идемпотентное повторное закрытие.
    #[test]
    fn silent_close_refusal_table() {
        let cases = [
            // (not_planned, reason, current, pr, branch, result_empty, refused)
            (false, None, S::Todo, false, false, true, true),
            (false, None, S::Analys, false, false, true, true),
            (false, Some("  "), S::Todo, false, false, true, true),
            (false, None, S::Todo, true, false, true, false),
            (false, None, S::Todo, false, true, true, false),
            (false, None, S::Todo, false, false, false, false),
            (true, None, S::Todo, false, false, true, false),
            (false, Some("дубль #1"), S::Todo, false, false, true, false),
            (false, None, S::Done, false, false, true, false),
        ];
        for (np, reason, current, pr, branch, empty, expected) in cases {
            let refused = silent_close_refused(SilentCloseProbe {
                not_planned: np,
                reason_present: reason.is_some_and(|r| !r.trim().is_empty()),
                current,
                has_pr: pr,
                has_branch: branch,
                result_empty: empty,
            });
            assert_eq!(
                refused, expected,
                "np={np} reason={reason:?} current={current:?} pr={pr} branch={branch} empty={empty}"
            );
        }
        assert!(
            close_refusal_text(7).contains(CLOSE_REFUSAL_MARK),
            "рецепт назван маркером"
        );
    }

    /// #2373: выход из Needs attention форсится в стадию-источник —
    /// с ответом только в prev, без ответа не открывается вовсе,
    /// легаси без prev — прежний resume-набор.
    #[test]
    fn needs_attention_resumes_only_to_source_stage() {
        let full = Depth::Full;
        let answer = Some("владелец: продолжай");
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::Testing,
                false,
                full,
                answer,
                Some(S::Testing)
            ),
            Some(true)
        );
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::InProgress,
                false,
                full,
                answer,
                Some(S::Testing)
            ),
            None,
            "чужая стадия при известном источнике запрещена"
        );
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::Testing,
                false,
                full,
                None,
                Some(S::Testing)
            ),
            None,
            "без ответа даже в источник закрыто"
        );
        assert_eq!(
            canon_verdict(S::NeedsAttention, S::InProgress, false, full, None, None),
            None,
            "без ответа resume-набор закрыт (#2608): NA→InProgress требует причину"
        );
        // #2608: дверь NA→UserReview — без окна и без ответа, при любом prev
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::UserReview,
                false,
                full,
                None,
                Some(S::Testing)
            ),
            Some(false),
            "NA→Review — агентская дверь без причины"
        );
        // #2608: UserReview→InProgress только с причиной (owner_answer)
        assert_eq!(
            canon_verdict(S::UserReview, S::InProgress, false, full, None, None),
            None,
            "без причины возврат в работу запрещён"
        );
        assert_eq!(
            canon_verdict(S::UserReview, S::InProgress, false, full, answer, None),
            Some(true),
            "с причиной — разрешён, ответ использован"
        );
        assert_eq!(
            canon_verdict(S::NeedsAttention, S::Testing, false, full, answer, None),
            Some(true),
            "легаси без prev: resume-набор как раньше"
        );
        // #2410: prev=Done (строка заходила в NA из терминального
        // статуса) — невалидный источник: фолбэк на resume-набор,
        // а не глухой отказ на все цели.
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::Testing,
                false,
                full,
                answer,
                Some(S::Done)
            ),
            Some(true),
            "prev=Done читается как неизвестный источник"
        );
        assert_eq!(
            canon_verdict(
                S::NeedsAttention,
                S::Done,
                false,
                full,
                answer,
                Some(S::Done)
            ),
            None,
            "Done не входит в resume-набор и с фолбэком"
        );
    }
}

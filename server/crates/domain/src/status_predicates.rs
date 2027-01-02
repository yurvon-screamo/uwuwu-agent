//! Ремонтные предикаты и акцент кнопки (#2608): второй impl-блок
//! Status под лимит размеров; судья NA-выхода — в status.rs.

use super::status::{valid_prev, PrimaryAction, SilentCloseProbe};
use super::task::{Depth, Status};

impl Status {
    /// Удаление: из любого статуса, кроме Deleted, только с причиной.
    pub fn can_delete(from: Self, reason_present: bool) -> bool {
        from != Status::Deleted && reason_present
    }

    /// Закрытие без результата (кнопка «Закрыть»): только эти статусы.
    pub fn can_close(from: Self) -> bool {
        matches!(
            from,
            Status::Todo | Status::Wait | Status::NeedsAttention | Status::UserReview
        )
    }

    /// Явное отклонение (`not_planned`) из Analys (#3089, слово владельца
    /// 27.12.2026): кнопка «Закрыть» — список `can_close`, плюс Analys
    /// только для объяснённого закрытия. In Progress/Testing — по-прежнему нет.
    pub fn can_close_rejected(from: Self) -> bool {
        Self::can_close(from) || from == Self::Analys
    }

    /// Возврат в работу из Done (ремонт): только Done и с причиной.
    /// Deleted→InProgress запрещён — у Deleted свой Restore.
    pub fn can_reopen(from: Self, reason_present: bool) -> bool {
        from == Status::Done && reason_present
    }

    /// Восстановление из Deleted: в валидный prev; без него — Todo.
    pub fn can_restore(from: Self, to: Self, prev: Option<Status>) -> bool {
        if from != Status::Deleted {
            return false;
        }
        match valid_prev(prev) {
            Some(source) => to == source,
            None => to == Status::Todo,
        }
    }

    /// Молчаливое закрытие пустой строки запрещено (#2497).
    pub fn silent_close_refused(probe: SilentCloseProbe) -> bool {
        let explained = probe.not_planned || probe.reason_present;
        let empty_row = !probe.has_pr && !probe.has_branch && probe.result_empty;
        !explained && probe.current != Status::Done && empty_row
    }

    /// Нужна ли причина для кнопки «Закрыть» (#3594): единственный судья
    /// пустой строки — сервер считает, UI читает готовый флаг. Пустая строка
    /// (нет PR, нет ветки, пуст результат) требует причину, кроме директ-строки
    /// в Review: её закрывает сам владелец, нажатие — его слово (#3572).
    pub fn close_needs_reason(
        current: Self,
        has_pr: bool,
        has_branch: bool,
        result_empty: bool,
        direct: bool,
    ) -> bool {
        !(direct && current == Self::UserReview)
            && Self::silent_close_refused(SilentCloseProbe {
                not_planned: false,
                reason_present: false,
                current,
                has_pr,
                has_branch,
                result_empty,
            })
    }

    /// Предохранитель входа в Review (#2352/#2482): automerge без
    /// заполненной PR-ячейки в Review не пускает; идемпотентность —
    /// не судится.
    pub fn review_entry_refused(
        target: Self,
        current: Self,
        automerge: bool,
        has_pr: bool,
    ) -> bool {
        target == Status::UserReview && current != Status::UserReview && automerge && !has_pr
    }

    /// Залитое действие шапки по таблице акцента #2604: не больше
    /// одной кнопки; в ReviewResult залитых нет.
    pub fn primary_action(
        from: Self,
        direct: bool,
        depth: Depth,
        prev: Option<Status>,
    ) -> Option<PrimaryAction> {
        use Status as S;
        let go = |to: S| Some(PrimaryAction::GoTo(to));
        match from {
            S::Draft => go(S::Analys),
            // Этап ревью аналитики удалён (#2968/#2981): аналитик завершает в Todo.
            S::Analys => go(S::Todo),
            S::Todo => {
                if direct || depth == Depth::Fast {
                    go(S::InProgress)
                } else {
                    go(S::Design)
                }
            }
            S::Wait => go(S::Todo),
            // Вход в ReviewPlan при Direct/Fast запрещён судьёй — для
            // таких классов из Design доступна только InProgress (#2608).
            S::Design => {
                if direct || depth == Depth::Fast {
                    go(S::InProgress)
                } else {
                    go(S::ReviewPlan)
                }
            }
            S::ReviewPlan => go(S::InProgress),
            S::InProgress => {
                if direct || depth.is_short() {
                    go(S::UserReview)
                } else {
                    go(S::ReviewResult)
                }
            }
            S::ReviewResult => None,
            S::Testing | S::ReviewTesting => go(S::UserReview),
            S::UserReview => Some(PrimaryAction::Close),
            S::NeedsAttention => {
                match valid_prev(prev).filter(|p| Self::can_resume_after_answer(*p)) {
                    // Источник в дизайн-стадии при Direct/Fast запрещён
                    // судьёй перехода — залита дверь в UserReview (#2608).
                    Some(source)
                        if matches!(source, S::Design | S::ReviewPlan)
                            && (direct || depth == Depth::Fast) =>
                    {
                        go(S::UserReview)
                    }
                    Some(source) => go(source),
                    None => Some(PrimaryAction::ResumePicker),
                }
            }
            S::Done | S::Deleted | S::Empty => None,
        }
    }
}

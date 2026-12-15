//! Матрица переходов статусов — единственный источник (#2608, канон
//! владельца #2604): рёбра базы, overlay direct/глубины, окна причины,
//! акцент кнопки, ремонтные предикаты, имена. Все слои (usecase-гард,
//! REST, адаптер, UI-кнопки) судят только отсюда; своих копий правил
//! у слоёв нет. Deleted/Done — не рёбра базы: удаление и закрытие
//! судят ремонтные предикаты ниже, Done — только close-путь.

use super::task::{Depth, Status};

/// Маркер отказа предохранителя входа в Review (адаптер маппит в 400).
pub const REVIEW_REFUSAL_MARK: &str = "#2482";
/// Маркер отказа гарда молчаливого закрытия (REST маппит в 400).
pub const CLOSE_REFUSAL_MARK: &str = "#2497";

/// Залитое действие шапки карточки (#2608): одно в шапке максимум.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryAction {
    /// Залитая кнопка перехода в статус (в NA — стадия-источник).
    GoTo(Status),
    /// NA без известного источника: залитая кнопка с пикером стадии.
    ResumePicker,
    /// UserReview: залитое «Закрыть».
    Close,
}

/// Проба гарда молчаливого закрытия (#2497): пустая pre-dev строка
/// (нет PR-ячейки, ветки и результата) в Done молча не закрывается.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SilentCloseProbe {
    pub not_planned: bool,
    pub reason_present: bool,
    pub current: Status,
    pub has_pr: bool,
    pub has_branch: bool,
    pub result_empty: bool,
}

pub(crate) fn answered(text: Option<&str>) -> bool {
    text.is_some_and(|t| !t.trim().is_empty())
}

/// Валидный источник NA/восстановления: не Empty и не Deleted.
pub(crate) fn valid_prev(prev: Option<Status>) -> Option<Status> {
    prev.filter(|p| !matches!(p, Status::Empty | Status::Deleted))
}

impl Status {
    /// Базовая матрица владельца (#2604): структурные рёбра без
    /// direct/глубины и без условия ответа. NA в базе — только
    /// UserReview (агентская дверь, #2608); выход в источник судит
    /// `can_transition_with_answer`. Вход в Wait — только Draft/Todo;
    /// вход в InProgress из Todo — overlay (Fast/Direct).
    pub fn can_transition(from: Self, to: Self) -> bool {
        use Status as S;
        if from == to {
            return true;
        }
        matches!(
            (from, to),
            (S::Draft, S::Analys | S::Wait)
                | (S::Analys, S::ReviewAnalys | S::NeedsAttention)
                | (S::ReviewAnalys, S::Todo | S::Analys | S::NeedsAttention)
                | (S::Todo, S::Design | S::NeedsAttention | S::Wait)
                | (S::Wait, S::Todo | S::Analys)
                | (S::Design, S::ReviewPlan | S::InProgress | S::NeedsAttention)
                | (S::ReviewPlan, S::Design | S::InProgress | S::NeedsAttention)
                | (
                    S::InProgress,
                    S::ReviewResult | S::Testing | S::NeedsAttention
                )
                | (
                    S::ReviewResult,
                    S::InProgress | S::Testing | S::NeedsAttention
                )
                | (
                    S::Testing,
                    S::UserReview | S::ReviewTesting | S::InProgress | S::NeedsAttention
                )
                | (
                    S::ReviewTesting,
                    S::UserReview | S::Testing | S::InProgress | S::NeedsAttention
                )
                | (S::UserReview, S::InProgress | S::NeedsAttention)
                | (S::NeedsAttention, S::UserReview)
        )
    }

    /// База + overlay direct/глубины: тест-контур короткой глубине
    /// закрыт; Design/ReviewPlan запрещены Direct/Fast; Todo→InProgress
    /// — только Fast/Direct; InProgress/ReviewResult→UserReview —
    /// Direct или короткая глубина (#2608).
    pub fn can_transition_with(from: Self, to: Self, direct: bool, depth: Depth) -> bool {
        use Status as S;
        if from == to {
            return true;
        }
        if (direct || depth == Depth::Fast) && matches!(to, S::Design | S::ReviewPlan) {
            return false;
        }
        if depth.is_short()
            && matches!(
                (from, to),
                (S::InProgress, S::Testing) | (S::ReviewResult, S::Testing)
            )
        {
            return false;
        }
        let overlay = match (from, to) {
            (S::Todo, S::InProgress) => direct || depth == Depth::Fast,
            (S::InProgress, S::UserReview) | (S::ReviewResult, S::UserReview) => {
                direct || depth.is_short()
            }
            _ => false,
        };
        overlay || Self::can_transition(from, to)
    }

    /// Стадии, из которых агент уходил в Needs attention с вопросом.
    pub fn can_resume_after_answer(to: Self) -> bool {
        use Status as S;
        matches!(
            to,
            S::Analys
                | S::ReviewAnalys
                | S::Design
                | S::ReviewPlan
                | S::InProgress
                | S::ReviewResult
                | S::Testing
                | S::ReviewTesting
                | S::UserReview
        )
    }

    /// Окно причины обязательно (#2604): NA→стадия-источник (или
    /// resume-набор при неизвестном источнике) и UserReview→InProgress.
    /// NA→UserReview окна не имеет; удаление судит `can_delete`.
    pub fn reason_required(from: Self, to: Self, prev: Option<Status>) -> bool {
        if from == Status::UserReview {
            return to == Status::InProgress;
        }
        if from != Status::NeedsAttention || to == Status::UserReview || to == from {
            return false;
        }
        match valid_prev(prev).filter(|p| Self::can_resume_after_answer(*p)) {
            Some(source) => to == source,
            None => Self::can_resume_after_answer(to),
        }
    }

    /// Единственный судья перехода с ответом владельца: NA-выходы,
    /// обязательность причины и удаление в Deleted — здесь (#2608).
    pub fn can_transition_with_answer(
        from: Self,
        to: Self,
        direct: bool,
        depth: Depth,
        owner_answer: Option<&str>,
        prev: Option<Status>,
    ) -> bool {
        if from == to {
            return true;
        }
        let yes = answered(owner_answer);
        if to == Status::Deleted {
            return Self::can_delete(from, yes);
        }
        if from == Status::NeedsAttention {
            if to == Status::UserReview {
                return true;
            }
            if !yes {
                return false;
            }
            return match valid_prev(prev).filter(|p| Self::can_resume_after_answer(*p)) {
                Some(source) => to == source,
                None => Self::can_resume_after_answer(to),
            };
        }
        if Self::reason_required(from, to, prev) {
            return yes && Self::can_transition_with(from, to, direct, depth);
        }
        Self::can_transition_with(from, to, direct, depth)
    }
}

impl Depth {
    /// Разбор имени глубины: канон и русские формы; иначе None.
    pub fn from_name(raw: &str) -> Option<Depth> {
        match raw.trim().to_lowercase().as_str() {
            "full" | "полный" => Some(Depth::Full),
            "lite" | "упрощённый" | "упрощенный" => Some(Depth::Lite),
            "fast" | "быстрый" => Some(Depth::Fast),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;

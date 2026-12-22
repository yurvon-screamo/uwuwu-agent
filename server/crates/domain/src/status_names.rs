//! Имена статусов: канон — доменное знание (#2608, прецедент
//! `Agent::name` #2425). usecase::naming только делегирует.

use super::task::Status;

impl Status {
    /// Все статусы канона без Empty (порядок = порядок доски).
    pub const ALL: [Status; 14] = [
        Status::Draft,
        Status::Analys,
        Status::Todo,
        Status::Design,
        Status::ReviewPlan,
        Status::InProgress,
        Status::ReviewResult,
        Status::Testing,
        Status::ReviewTesting,
        Status::UserReview,
        Status::Done,
        Status::NeedsAttention,
        Status::Wait,
        Status::Deleted,
    ];

    /// Каноническое имя статуса (колонка доски); Empty — без имени.
    pub const fn name(self) -> &'static str {
        match self {
            Status::Draft => "Draft",
            Status::Analys => "Analys",
            Status::ReviewAnalys => "Review Analys",
            Status::Todo => "Todo",
            Status::Design => "Design",
            Status::ReviewPlan => "Plan review",
            Status::InProgress => "In Progress",
            Status::ReviewResult => "Result review",
            Status::Testing => "Testing",
            Status::ReviewTesting => "Testing review",
            Status::UserReview => "Review",
            Status::Done => "Done",
            Status::NeedsAttention => "Needs attention",
            Status::Wait => "Wait",
            Status::Deleted => "Deleted",
            Status::Empty => "",
        }
    }

    /// Все валидные имена: канон первым, легаси-русские — чтение (#1383).
    pub const fn names(self) -> &'static [&'static str] {
        match self {
            Status::ReviewPlan => &["Plan review", "Ревью плана"],
            Status::ReviewResult => &["Result review", "Ревью результата"],
            Status::Testing => &["Testing", "Тестирование"],
            Status::ReviewTesting => &["Testing review", "Ревью тестирования"],
            Status::Wait => &["Wait", "Вейт"],
            Status::Empty => &[],
            s => {
                // одиночное каноническое имя: литерал на вариант выше
                match s {
                    Status::Draft => &["Draft"],
                    Status::Analys => &["Analys"],
                    Status::ReviewAnalys => &["Review Analys"],
                    Status::Todo => &["Todo"],
                    Status::Design => &["Design"],
                    Status::InProgress => &["In Progress"],
                    Status::UserReview => &["Review"],
                    Status::Done => &["Done"],
                    Status::NeedsAttention => &["Needs attention"],
                    Status::Deleted => &["Deleted"],
                    _ => &[],
                }
            }
        }
    }

    /// Парсинг имени носителя: канон и легаси, мусор → Empty.
    pub fn parse(raw: &str) -> Status {
        Self::parse_strict(raw).unwrap_or(Status::Empty)
    }

    /// Строгий парсинг: имя из `names()` варианта, иначе None.
    /// `Review Analys` — легаси-имя вне ALL (этап ревью аналитики удалён
    /// #2968, статус убран из видимых списков #2981): строки-наследие
    /// читаются своим вариантом и свипаются в Todo проходом аналитика.
    pub fn parse_strict(raw: &str) -> Option<Status> {
        let raw = raw.trim();
        if raw == "Review Analys" {
            return Some(Status::ReviewAnalys);
        }
        Self::ALL.into_iter().find(|s| s.names().contains(&raw))
    }
}

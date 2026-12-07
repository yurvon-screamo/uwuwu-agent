//! Вопрос агента роли задачи (#2007): адресация «строка × роль» и
//! жизненный цикл доставки. Чистый домен: словарь ролей и правила
//! переходов; сериализация записи живёт в юзкейс-слое (домен без
//! зависимостей — канон lib.rs).

use crate::agent::Agent;
use crate::task::Slot;

/// Роль-адресат вопроса: пять слотов стадий конвейера. Аналитик и дример
/// вне среза (#2007, план): мастер-привязка проекта не имеет слота.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionRole {
    /// Дев-семья: поле «Сессия dev» покрывает Design и Dev.
    Author,
    PlanReviewer,
    CodeReviewer,
    Tester,
    TestReviewer,
}

impl QuestionRole {
    /// Все роли — вход пина полноты словаря (дескриптор тула, парсер).
    pub const ALL: [QuestionRole; 5] = [
        Self::Author,
        Self::PlanReviewer,
        Self::CodeReviewer,
        Self::Tester,
        Self::TestReviewer,
    ];

    /// Стабильное имя в проводе тула и в state. Меняется только вместе
    /// с пин-тестом словаря: агент называет роль этим словом.
    pub fn wire(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::PlanReviewer => "plan-reviewer",
            Self::CodeReviewer => "code-reviewer",
            Self::Tester => "tester",
            Self::TestReviewer => "test-reviewer",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.wire() == raw.trim())
    }

    /// Слот-носитель сессии роли: резолв ячейки строки и модели доставки.
    pub fn slot(self) -> Slot {
        match self {
            Self::Author => Slot::Dev,
            Self::PlanReviewer => Slot::PlanReview,
            Self::CodeReviewer => Slot::ResultReview,
            Self::Tester => Slot::Test,
            Self::TestReviewer => Slot::TestReview,
        }
    }

    /// Агент роли: пин перед ходом доставки (#1300). Словарь один —
    /// соответствие слоту держит пин-тест.
    pub fn agent(self) -> Agent {
        match self {
            Self::Author => Agent::Developer,
            Self::PlanReviewer => Agent::PlanReviewer,
            Self::CodeReviewer => Agent::CodeQualityReviewer,
            Self::Tester => Agent::Tester,
            Self::TestReviewer => Agent::TestReviewer,
        }
    }
}

/// Почему вопрос остался без ответа роли. Цель, где она существовала,
/// несёт причина: по ней `task_answer` сверяет поздний ответ роли.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnansweredReason {
    /// Сессии роли в ячейке нет вовсе (снята переходом/чисткой).
    NoSession,
    /// Сессия была, но проба liveness вернула Dead (404/400).
    TargetGone,
    /// Не доставлен: пик-окно/CUP/занятая цель — TTL истёк.
    Undelivered { target: String },
    /// Доставлен, но роль молчит — TTL истёк.
    Silent { target: String },
}

impl UnansweredReason {
    /// Сессия цели, если причина её знает.
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::NoSession | Self::TargetGone => None,
            Self::Undelivered { target } | Self::Silent { target } => Some(target),
        }
    }

    /// Стабильное слово причины для промптов и логов.
    pub fn wire(&self) -> &'static str {
        match self {
            Self::NoSession => "no session",
            Self::TargetGone => "target gone",
            Self::Undelivered { .. } => "not delivered (peak/CUP)",
            Self::Silent { .. } => "silent",
        }
    }
}

/// Кто закрыл вопрос: сессия роли или сам спрашивающий свежим прочтением.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerBy {
    Role,
    FreshRead,
}

impl AnswerBy {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::FreshRead => "fresh-read",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "role" => Some(Self::Role),
            "fresh-read" => Some(Self::FreshRead),
            _ => None,
        }
    }
}

/// Состояние вопроса. Цель живёт в состоянии там, где она есть, — один
/// носитель «нет сессии» (план r4, Low-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionState {
    /// Принят, промпт ещё не доставлен.
    Queued { target: String },
    /// Промпт доставлен; `target_was_holder` — цель держала стадию строки
    /// на момент доставки (вход эвристики дрейфа статуса).
    Delivered {
        target: String,
        at: u64,
        target_was_holder: bool,
    },
    /// Ответа нет: причина и момент исхода.
    Unanswered { reason: UnansweredReason, at: u64 },
    /// Ответ опубликован.
    Answered {
        comment_id: String,
        by: AnswerBy,
        at: u64,
    },
}

/// Отказ перехода: состояние не принимает событие.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionError {
    /// Вопрос уже закрыт ответом.
    Closed,
    /// Доставить можно только из `Queued`.
    NotQueued,
}

impl QuestionState {
    /// Сессия цели, если состояние её знает.
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Queued { target } | Self::Delivered { target, .. } => Some(target),
            Self::Unanswered { reason, .. } => reason.target(),
            Self::Answered { .. } => None,
        }
    }

    /// Открытый вопрос: ждёт ответа (подавление пинга, GC, «открытый» в капе).
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Queued { .. } | Self::Delivered { .. })
    }

    /// Закрыт ответом: новый ответ отвергается.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Answered { .. })
    }

    /// Принимает ответ роли: открыт либо исход сохранил цель.
    /// `NoSession`/`TargetGone` — цель мертва/неизвестна, ответить может
    /// только спрашивающий свежим прочтением.
    pub fn accepts_role_answer(&self) -> bool {
        match self {
            Self::Queued { .. } | Self::Delivered { .. } => true,
            Self::Unanswered { reason, .. } => reason.target().is_some(),
            Self::Answered { .. } => false,
        }
    }

    /// Принимает свежее прочтение: любой незакрытый вопрос — нашёл ответ
    /// сам, закрывай и снимай ожидание.
    pub fn accepts_fresh_read(&self) -> bool {
        !self.is_closed()
    }

    pub fn deliver(self, at: u64, target_was_holder: bool) -> Result<Self, TransitionError> {
        match self {
            Self::Queued { target } => Ok(Self::Delivered {
                target,
                at,
                target_was_holder,
            }),
            Self::Answered { .. } => Err(TransitionError::Closed),
            _ => Err(TransitionError::NotQueued),
        }
    }

    /// Исход «ответа нет». Из `Answered` — отказ: ответ уже есть.
    pub fn unanswered(self, reason: UnansweredReason, at: u64) -> Result<Self, TransitionError> {
        if self.is_closed() {
            return Err(TransitionError::Closed);
        }
        Ok(Self::Unanswered { reason, at })
    }

    /// Ответ опубликован. Повторный ответ — отказ.
    pub fn answer(self, comment_id: &str, by: AnswerBy, at: u64) -> Result<Self, TransitionError> {
        if self.is_closed() {
            return Err(TransitionError::Closed);
        }
        Ok(Self::Answered {
            comment_id: comment_id.to_string(),
            by,
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_are_stable_and_parse_round_trips() {
        for role in QuestionRole::ALL {
            assert_eq!(QuestionRole::parse(role.wire()), Some(role));
        }
        assert_eq!(
            QuestionRole::ALL.map(QuestionRole::wire),
            [
                "author",
                "plan-reviewer",
                "code-reviewer",
                "tester",
                "test-reviewer"
            ]
        );
        assert_eq!(QuestionRole::parse("analyst"), None);
        assert_eq!(QuestionRole::parse("Author"), None);
    }

    #[test]
    fn role_agent_matches_slot_agent() {
        for role in QuestionRole::ALL {
            assert_eq!(
                Some(role.agent()),
                Agent::of_slot(role.slot()),
                "{:?}: роль и слот разъехались",
                role
            );
        }
    }

    #[test]
    fn queued_delivers_once() {
        let queued = QuestionState::Queued {
            target: "ses_a".into(),
        };
        let delivered = queued
            .clone()
            .deliver(10, true)
            .expect("queued → delivered");
        assert_eq!(
            delivered,
            QuestionState::Delivered {
                target: "ses_a".into(),
                at: 10,
                target_was_holder: true
            }
        );
        assert_eq!(
            delivered.clone().deliver(11, false),
            Err(TransitionError::NotQueued)
        );
    }

    #[test]
    fn unanswered_keeps_target_for_late_role_answer() {
        let silent = QuestionState::Delivered {
            target: "ses_a".into(),
            at: 10,
            target_was_holder: false,
        }
        .unanswered(
            UnansweredReason::Silent {
                target: "ses_a".into(),
            },
            20,
        )
        .expect("delivered → unanswered");
        assert_eq!(silent.target(), Some("ses_a"));
        assert!(silent.accepts_role_answer());
        assert!(silent.accepts_fresh_read());

        let gone = QuestionState::Queued {
            target: "ses_b".into(),
        }
        .unanswered(UnansweredReason::TargetGone, 20)
        .expect("queued → unanswered");
        assert_eq!(gone.target(), None);
        assert!(!gone.accepts_role_answer());
        assert!(gone.accepts_fresh_read());
    }

    #[test]
    fn answered_is_closed_and_rejects_everything() {
        let answered = QuestionState::Queued {
            target: "ses_a".into(),
        }
        .answer("c_1", AnswerBy::Role, 30)
        .expect("queued → answered");
        assert!(answered.is_closed());
        assert!(!answered.is_open());
        assert_eq!(
            answered.clone().answer("c_2", AnswerBy::FreshRead, 31),
            Err(TransitionError::Closed)
        );
        assert_eq!(
            answered.clone().unanswered(UnansweredReason::NoSession, 31),
            Err(TransitionError::Closed)
        );
        assert_eq!(answered.deliver(31, false), Err(TransitionError::Closed));
    }

    #[test]
    fn fresh_read_closes_every_open_state() {
        for state in [
            QuestionState::Queued {
                target: "ses_a".into(),
            },
            QuestionState::Delivered {
                target: "ses_a".into(),
                at: 1,
                target_was_holder: false,
            },
            QuestionState::Unanswered {
                reason: UnansweredReason::NoSession,
                at: 2,
            },
        ] {
            assert!(state.accepts_fresh_read(), "{state:?}");
            assert!(state
                .answer("c_9", AnswerBy::FreshRead, 3)
                .expect("fresh read closes")
                .is_closed());
        }
    }

    #[test]
    fn answer_by_wire_round_trips() {
        for by in [AnswerBy::Role, AnswerBy::FreshRead] {
            assert_eq!(AnswerBy::parse(by.wire()), Some(by));
        }
        assert_eq!(AnswerBy::parse("owner"), None);
    }
}

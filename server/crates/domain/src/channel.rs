//! Каналы комментариев задачи (#2399): пользовательский канал выделен
//! отдельно; рабочие каналы — пары исполнитель+ревьювер своей стадии.
//! Имена на носителе — `usecase::naming`; здесь только доменные правила.

use crate::agent::Agent;
use crate::task::Slot;

/// Канал комментария задачи.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CommentChannel {
    /// Коммуникация с пользователем (владелец ⇄ агент-исполнитель).
    User,
    /// Пара аналитик + ревьюер аналитики.
    Analys,
    /// Пара дизайн (разработчик на Design) + ревьюер плана.
    Design,
    /// Пара разработчик + ревьюер кода.
    Dev,
    /// Пара тестировщик + ревьюер тестов.
    Test,
    /// Системные записи конвейера (не пользовательский канал).
    #[default]
    System,
}

impl CommentChannel {
    /// Рабочий канал слота стадии.
    pub fn of_slot(slot: Slot) -> Option<Self> {
        Some(match slot {
            Slot::Design | Slot::PlanReview => Self::Design,
            Slot::Dev | Slot::ResultReview => Self::Dev,
            Slot::Test | Slot::TestReview => Self::Test,
        })
    }

    /// Рабочий канал агента. Developer — основная пара Dev (Design-слот
    /// того же агента резолвится по слоту, см. `of_slot`); Dreamer пары
    /// не имеет.
    pub fn of_agent(agent: Agent) -> Option<Self> {
        Some(match agent {
            Agent::Analyst | Agent::AnalystReviewer => Self::Analys,
            Agent::PlanReviewer => Self::Design,
            Agent::Developer | Agent::CodeQualityReviewer => Self::Dev,
            Agent::Tester | Agent::TestReviewer => Self::Test,
            Agent::Dreamer => return None,
        })
    }

    /// Видимость в spawn-контексте слота: свой парный канал + канал
    /// пользователя + системный. Дев-семья (Design|Dev — один агент и
    /// одна ячейка сессии) видит оба своих канала: вердикт плана
    /// (Design) доезжает до границы разработки. Канал Analys слоту не
    /// принадлежит: аналитическая волна ячейки слота не имеет, её
    /// контекст режется фильтром чтения по промпту волны.
    pub fn visible_to_slot(self, slot: Slot) -> bool {
        if matches!(self, Self::User | Self::System) {
            return true;
        }
        match slot {
            Slot::Design | Slot::Dev => matches!(self, Self::Design | Self::Dev),
            Slot::PlanReview => self == Self::Design,
            Slot::ResultReview => self == Self::Dev,
            Slot::Test | Slot::TestReview => self == Self::Test,
        }
    }

    /// Допустимость записи агента в канал — единственный владелец
    /// правила (все поверхности записи зовут его): системный запрещён
    /// всегда; пользовательский — всегда (вопрос владельцу); парный —
    /// по ролям автора (`own_pairs`, дев-семья несёт обе пары). При
    /// пустом `own_pairs` роль автора не установлена (ручная сессия,
    /// аналитическая волна без ячейки слота): любой не-системный канал
    /// разрешён — вызывающий называет его явно или наследует по треду
    /// осознанно; известная роль сужает множество до своих пар.
    pub fn allows_agent_write(self, own_pairs: &[Self]) -> bool {
        self != Self::System
            && (own_pairs.is_empty() || self == Self::User || own_pairs.contains(&self))
    }

    /// Все каналы (порядок = порядок вкладок и перечисления в отказах).
    pub const ALL: [Self; 6] = [
        Self::User,
        Self::Analys,
        Self::Design,
        Self::Dev,
        Self::Test,
        Self::System,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_channels_form_pairs() {
        assert_eq!(
            CommentChannel::of_slot(Slot::Design),
            Some(CommentChannel::Design)
        );
        assert_eq!(
            CommentChannel::of_slot(Slot::PlanReview),
            Some(CommentChannel::Design)
        );
        assert_eq!(
            CommentChannel::of_slot(Slot::Dev),
            Some(CommentChannel::Dev)
        );
        assert_eq!(
            CommentChannel::of_slot(Slot::ResultReview),
            Some(CommentChannel::Dev)
        );
        assert_eq!(
            CommentChannel::of_slot(Slot::Test),
            Some(CommentChannel::Test)
        );
        assert_eq!(
            CommentChannel::of_slot(Slot::TestReview),
            Some(CommentChannel::Test)
        );
    }

    #[test]
    fn agent_channels_form_pairs() {
        assert_eq!(
            CommentChannel::of_agent(Agent::Analyst),
            CommentChannel::of_agent(Agent::AnalystReviewer)
        );
        assert_eq!(
            CommentChannel::of_agent(Agent::Developer),
            CommentChannel::of_agent(Agent::CodeQualityReviewer)
        );
        assert_eq!(CommentChannel::of_agent(Agent::Dreamer), None);
    }

    #[test]
    fn visibility_keeps_user_and_system_for_every_slot() {
        for slot in Slot::ALL {
            assert!(CommentChannel::User.visible_to_slot(slot), "{slot:?}");
            assert!(CommentChannel::System.visible_to_slot(slot), "{slot:?}");
        }
        // чужой парный канал слоту не виден
        assert!(!CommentChannel::Test.visible_to_slot(Slot::Dev));
        // #2695: доставка вердикта ревьюера тестеру живёт в точке wakeup
        // (B2), доменное правило не расширено
        assert!(!CommentChannel::Dev.visible_to_slot(Slot::Test));
        assert!(!CommentChannel::Analys.visible_to_slot(Slot::PlanReview));
        // дев-семья видит оба своих канала
        assert!(CommentChannel::Design.visible_to_slot(Slot::Dev));
        assert!(CommentChannel::Dev.visible_to_slot(Slot::Design));
    }

    #[test]
    fn agent_write_rules() {
        let dev = [CommentChannel::Dev];
        assert!(CommentChannel::User.allows_agent_write(&dev));
        assert!(CommentChannel::Dev.allows_agent_write(&dev));
        assert!(!CommentChannel::Test.allows_agent_write(&dev));
        assert!(!CommentChannel::System.allows_agent_write(&dev));
        // Неустановленная роль: любой не-системный разрешён
        // (аналитическая волна и ручные сессии называют канал явно).
        assert!(CommentChannel::User.allows_agent_write(&[]));
        assert!(CommentChannel::Dev.allows_agent_write(&[]));
        assert!(CommentChannel::Analys.allows_agent_write(&[]));
        assert!(!CommentChannel::System.allows_agent_write(&[]));
        // Дев-семья: обе пары.
        let family = [CommentChannel::Design, CommentChannel::Dev];
        assert!(CommentChannel::Design.allows_agent_write(&family));
        assert!(!CommentChannel::Analys.allows_agent_write(&family));
    }
}

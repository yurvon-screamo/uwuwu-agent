//! Имена и полный список агентов конвейера (#2425): источник селектов
//! UI и конфига крона без копии литералов в потребителях. Отдельный
//! файл — канон размера 200 строк на `agent.rs` (uwuwu#2333).

use crate::agent::Agent;

impl Agent {
    /// Все спавнящиеся роли одним списком: источник перечислений для
    /// селектов UI и прочих потребителей без копии литералов (#2425).
    /// Ролей семь: вариант ревью аналитики снесён с #2984 (этап удалён
    /// #2968, из видимых списков убран #2981).
    pub const ALL: [Agent; 7] = [
        Agent::Developer,
        Agent::PlanReviewer,
        Agent::CodeQualityReviewer,
        Agent::Tester,
        Agent::TestReviewer,
        Agent::Dreamer,
        Agent::Analyst,
    ];

    /// Каноническое имя агента опенкода (agent-параметр create_session,
    /// конфиг крона). Новый вариант enum не соберётся без имени здесь.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Developer => "developer",
            Agent::PlanReviewer => "plan-reviewer",
            Agent::CodeQualityReviewer => "code-quality-reviewer",
            Agent::Tester => "tester",
            Agent::TestReviewer => "test-reviewer",
            Agent::Dreamer => "dreamer",
            Agent::Analyst => "analyst",
        }
    }
}

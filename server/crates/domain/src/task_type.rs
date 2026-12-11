//! Тип задачи (нативный issue Type; канон AGENTS.md). Управляет пайплайном:
//! Bug → строго TDD, Spike → код не писать. Idea/Analys выведены из канона
//! (#1135): идеи прорабатывает аналитик до feature-уровня. Legacy слит в
//! Refactoring (#2163): снос и сансет легаси-кода — та же работа над формой
//! кода без новой функциональности.

/// Тип задачи канона досок uwuwu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskType {
    Bug,
    Spike,
    Docs,
    Other,
    Feature,
    Refactoring,
    Qa,
    Infrastructure,
}

impl TaskType {
    // имена/парсинг — usecase::naming (конфигурация, не домен)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_variants_canonical() {
        // 8 типов канона (#2163: legacy слит в refactoring; idea/analys
        // удалены #1135) — компилятор держит состав
        let _ = [
            TaskType::Bug,
            TaskType::Spike,
            TaskType::Docs,
            TaskType::Other,
            TaskType::Feature,
            TaskType::Refactoring,
            TaskType::Qa,
            TaskType::Infrastructure,
        ];
    }
}

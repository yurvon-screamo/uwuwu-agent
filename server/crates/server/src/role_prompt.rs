//! Промпт роли по имени (uwuwu#3250, UC-А2): зеркала `agents/<role>.md`
//! (`roles/<role>.md`, зашиты в бинарь) отдаются дословно через тул MCP
//! `role_prompt` — клиенты вне фабрики (Muse) не грузят методички как
//! определение агента. Пин побайтового равенства зеркал источнику —
//! `role_prompt_tests`; причину зеркала (корень сборки Railway) называет
//! план uwuwu#3250.

/// Доступные роли в алфавите — список отказа для неизвестной роли.
pub const ROLES: &[&str] = &[
    "analyst",
    "code-quality-reviewer",
    "developer",
    "dreamer",
    "plan-reviewer",
    "test-reviewer",
    "tester",
];

/// Текст роли дословно либо отказ с перечнем доступных ролей.
pub fn role_prompt(role: &str) -> Result<&'static str, String> {
    match role {
        "analyst" => Ok(include_str!("../roles/analyst.md")),
        "code-quality-reviewer" => Ok(include_str!("../roles/code-quality-reviewer.md")),
        "developer" => Ok(include_str!("../roles/developer.md")),
        "dreamer" => Ok(include_str!("../roles/dreamer.md")),
        "plan-reviewer" => Ok(include_str!("../roles/plan-reviewer.md")),
        "test-reviewer" => Ok(include_str!("../roles/test-reviewer.md")),
        "tester" => Ok(include_str!("../roles/tester.md")),
        other => Err(format!(
            "unknown role «{other}»; available: {}",
            ROLES.join(", ")
        )),
    }
}

#[cfg(test)]
#[path = "role_prompt_tests.rs"]
mod tests;

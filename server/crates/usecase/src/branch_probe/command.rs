//! Команда пробы для run_shell (#2610, форма — #2705): сборка
//! `bash -c '<script>' probe '<branch>'` с одинарными кавычками.
//! Heredoc-формы здесь быть не должно: shell исполнителя — fish,
//! он отклоняет heredoc-редирект на парсинге целиком, и проба
//! умирала «unparseable», блокируя закрытие любой строки с
//! веткой. Одинарные кавычки fish переваривает; внутри них
//! fish/bash/sh ничего не расширяют. Ветка валидирована
//! BranchName выше; кавычка всё равно экранируется идиомой `'\''`.

use super::PROBE_SCRIPT;

/// Один одинарный кавычковой аргумент shell: литерал кавычки —
/// идиома `'\''`. Скрипт пробы бэкслешей не содержит (пин —
/// shell-тест скрипта).
fn shell_single_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Команда run_shell: скрипт пробы как есть, ветка — $1 (`probe`
/// занимает $0).
pub(super) fn probe_command(branch: &str) -> String {
    format!(
        "bash -c {} probe {}",
        shell_single_quoted(PROBE_SCRIPT.trim_end()),
        shell_single_quoted(branch)
    )
}

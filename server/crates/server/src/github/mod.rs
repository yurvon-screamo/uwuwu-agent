//! GitHub-адаптеры PR-контура: PR-шлюз (prgate) и проверки (prgate_checks).
//! Доска хаба на GitHub снесена в #2349 (носитель задач — PostgreSQL).

mod master_ci;
mod master_ci_rules;
mod prgate;
mod prgate_checks;

/// Жёсткий таймаут HTTP-клиентов контура (#1502): клиент без таймаута при
/// зависшем запросе блокирует однопоточный tick_loop. Значение — из
/// `[github] http_timeout_secs` config.toml; положительность проверяется
/// на старте (`Config::validate_runtime`).
pub(crate) fn http_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(uwuwu_usecase::runtime_values::http_timeout_secs())
}

pub use prgate::{parse_pr_url, GhPrGateway};

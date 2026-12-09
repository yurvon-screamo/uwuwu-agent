//! Операционные значения рантайма (uwuwu#1726): прод берёт их из файла
//! `UWUWU_SERVER_CONFIG` через `init_from_str`. Встроенный `config.toml` —
//! только шов для in-process тестов, которые не грузят файл через `Config::load`.
//! Отсутствующий ключ — громкий отказ с именем.

use std::sync::OnceLock;

static RAW: OnceLock<toml::Value> = OnceLock::new();

/// Инициализация из фактически загруженного конфига: прод-поведение
/// определяется файлом из UWUWU_SERVER_CONFIG, а не встроенной копией.
pub fn init_from_str(src: &str) -> Result<(), String> {
    let value: toml::Value = toml::from_str(src).map_err(|e| e.to_string())?;
    let _ = RAW.set(value);
    Ok(())
}

fn raw() -> &'static toml::Value {
    RAW.get_or_init(|| {
        // Тестовый шов: in-process фикстуры не загружают файл через Config::load.
        let src = include_str!("../../../config.toml");
        toml::from_str(src).expect("server/config.toml: валидный TOML (uwuwu#1726)")
    })
}

fn value(section: &str, key: &str) -> &'static toml::Value {
    raw()
        .get(section)
        .and_then(|table| table.get(key))
        .unwrap_or_else(|| panic!("config.toml: нет [{section}] {key} (uwuwu#1726)"))
}

/// Корневой tick poll_sec (#1831): верхняя граница пинов HTTP-таймаутов —
/// висящий вызов без собственного бюджета не глотает тик целиком
/// (величину держит validate_runtime: 10..=3600, здесь просто чтение).
pub fn poll_sec() -> u64 {
    raw()
        .get("poll_sec")
        .and_then(|v| v.as_integer())
        .map(|v| v as u64)
        .unwrap_or_else(|| panic!("config.toml: нет poll_sec или не число"))
}

/// Число с явным приведением; неверный тип — отказ с именем ключа.
pub fn usize_of(section: &str, key: &str) -> usize {
    value(section, key)
        .as_integer()
        .unwrap_or_else(|| panic!("config.toml: [{section}] {key} не число")) as usize
}

pub fn u64_of(section: &str, key: &str) -> u64 {
    usize_of(section, key) as u64
}

pub fn u32_of(section: &str, key: &str) -> u32 {
    usize_of(section, key) as u32
}

pub fn bool_of(section: &str, key: &str) -> bool {
    value(section, key)
        .as_bool()
        .unwrap_or_else(|| panic!("config.toml: [{section}] {key} не bool"))
}

pub fn text(section: &str, key: &str) -> String {
    value(section, key)
        .as_str()
        .unwrap_or_else(|| panic!("config.toml: [{section}] {key} не строка"))
        .to_string()
}

/// Секция «имя → строка» (карты моделей).
pub fn table(section: &str, key: &str) -> std::collections::HashMap<String, String> {
    value(section, key)
        .as_table()
        .unwrap_or_else(|| panic!("config.toml: [{section}] {key} не таблица"))
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_str()
                    .unwrap_or_else(|| panic!("config.toml: [{section}] {key}.{k} не строка"))
                    .to_string(),
            )
        })
        .collect()
}

/// Карты моделей: единственный носитель — `[executor]` config.toml.
pub mod executor {
    use super::*;
    pub fn models() -> std::collections::HashMap<String, String> {
        table("executor", "models")
    }
    pub fn aliases() -> std::collections::HashMap<String, String> {
        table("executor", "model_aliases")
    }
}

/// Удобные доступы для часто используемых секций.
pub mod search {
    use super::*;
    pub fn budget() -> usize {
        usize_of("search", "semantic_sync_budget")
    }
    pub fn model() -> String {
        text("search", "embed_model")
    }
    pub fn dims() -> usize {
        usize_of("search", "embed_dims")
    }
    pub fn batch() -> usize {
        usize_of("search", "embed_batch")
    }
    pub fn connect_secs() -> u64 {
        u64_of("search", "connect_secs")
    }
    pub fn query_total_secs() -> u64 {
        u64_of("search", "query_total_secs")
    }
    pub fn batch_total_secs() -> u64 {
        u64_of("search", "batch_total_secs")
    }
    pub fn chunk_chars() -> usize {
        usize_of("search", "chunk_chars")
    }
    pub fn digest_chars() -> usize {
        usize_of("search", "digest_chars")
    }
    pub fn recent_issues_cap() -> usize {
        usize_of("search", "recent_issues_cap")
    }
    pub fn overfetch() -> usize {
        usize_of("search", "query_overfetch_factor")
    }
    pub fn retention_secs() -> u64 {
        u64_of("search", "retention_secs")
    }
    pub fn backoff_ms() -> u64 {
        u64_of("search", "sync_backoff_ms")
    }
}

pub mod pipeline {
    use super::*;
    pub fn peak_provider() -> String {
        text("pipeline", "peak_provider")
    }
    pub fn sweep_cap() -> usize {
        usize_of("pipeline", "sweep_batch_cap")
    }
    pub fn budget_floor() -> u64 {
        u64_of("pipeline", "budget_floor")
    }
    pub fn env_gc_cap() -> usize {
        usize_of("pipeline", "env_gc_batch_cap")
    }
    pub fn env_gc_deadline_ms() -> u64 {
        u64_of("pipeline", "env_gc_verdict_deadline_ms")
    }
    pub fn clean_cap() -> usize {
        usize_of("pipeline", "clean_batch_cap")
    }
    pub fn task_env_gc_script() -> String {
        text("pipeline", "task_env_gc_script")
    }
    pub fn spawn_cooldown_ms() -> u64 {
        u64_of("pipeline", "spawn_cooldown_ms")
    }
    pub fn stall_silence_ms() -> u64 {
        u64_of("pipeline", "stall_silence_ms")
    }
    pub fn stall_ping_every_ms() -> u64 {
        u64_of("pipeline", "stall_ping_every_ms")
    }
    pub fn stall_max_pings() -> u32 {
        u32_of("pipeline", "stall_max_pings")
    }
    pub fn stall_soft_silence_ms() -> u64 {
        u64_of("pipeline", "stall_soft_silence_ms")
    }
    pub fn stall_soft_every_ms() -> u64 {
        u64_of("pipeline", "stall_soft_every_ms")
    }
    pub fn probe_degrade_min_rows() -> usize {
        usize_of("pipeline", "probe_degrade_min_rows")
    }
    pub fn session_lost_escalate_after() -> u32 {
        u32_of("pipeline", "session_lost_escalate_after")
    }
    pub fn review_round_cap() -> u32 {
        u32_of("pipeline", "review_round_cap")
    }
    pub fn task_env_command_budget_ms() -> u64 {
        u64_of("pipeline", "task_env_command_budget_ms")
    }
    pub fn cron_dir() -> String {
        text("pipeline", "cron_dir")
    }
    pub fn cron_run_silence_ms() -> u64 {
        u64_of("pipeline", "cron_run_silence_ms")
    }
    pub fn incident_cooldown_ms() -> u64 {
        u64_of("pipeline", "incident_cooldown_ms")
    }
    pub fn verify_attempts() -> usize {
        usize_of("pipeline", "verify_attempts")
    }
    pub fn verify_pause_ms() -> u64 {
        u64_of("pipeline", "verify_pause_ms")
    }
    pub fn state_cap() -> usize {
        usize_of("pipeline", "state_cap")
    }
    pub fn sidecar_timeout_ms() -> u64 {
        u64_of("pipeline", "sidecar_timeout_ms")
    }
    pub fn spawns_max_per_hour() -> usize {
        usize_of("pipeline", "spawns_max_per_hour")
    }
    /// Вопросы между агентами по задаче (#2007): выключатель прохода
    /// доставки. Тулы при выключенном механизме честно отказывают
    /// (`task_answer` работает — заданный вопрос надо закрывать).
    pub fn questions_enabled() -> bool {
        bool_of("pipeline", "questions_enabled")
    }
    /// Кап вопросов на пару (строка × роль) за раунд стадии.
    pub fn questions_round_cap() -> u32 {
        u32_of("pipeline", "questions_round_cap")
    }
    /// TTL вопроса: исход «ответа нет» и снятие подавления пинга.
    pub fn questions_ttl_ms() -> u64 {
        u64_of("pipeline", "questions_ttl_ms")
    }
}

pub mod github {
    use super::*;
    pub fn http_timeout_secs() -> u64 {
        u64_of("github", "http_timeout_secs")
    }
    pub fn rest_per_page() -> usize {
        usize_of("github", "rest_per_page")
    }
    pub fn gql_budget_low() -> u64 {
        u64_of("github", "gql_budget_low")
    }
    pub fn wiki_cache_ttl_secs() -> u64 {
        u64_of("github", "wiki_cache_ttl_secs")
    }
    pub fn page_size() -> usize {
        usize_of("github", "page_size")
    }
    pub fn max_pages() -> usize {
        usize_of("github", "max_pages")
    }
    /// Повтор транспорта: пауза уже живёт в конфиге, аксессора не было.
    pub fn transport_retry_pause_ms() -> u64 {
        u64_of("github", "transport_retry_pause_ms")
    }
    pub fn transport_retry_attempts() -> u32 {
        u32_of("github", "transport_retry_attempts")
    }
    /// Точный поиск по вике (#2053): таймаут загрузки tarball.
    pub fn docs_grep_timeout_secs() -> u64 {
        u64_of("github", "docs_grep_timeout_secs")
    }
    /// Общий дедлайн вызова (загрузка + разбор), повтор внутри него.
    pub fn docs_grep_deadline_secs() -> u64 {
        u64_of("github", "docs_grep_deadline_secs")
    }
    pub fn docs_grep_docs_cap() -> usize {
        usize_of("github", "docs_grep_docs_cap")
    }
    pub fn docs_grep_text_cap_bytes() -> usize {
        usize_of("github", "docs_grep_text_cap_bytes")
    }
}

pub mod blob {
    use super::*;
    pub fn max_bytes() -> usize {
        usize_of("blob", "max_bytes")
    }
    pub fn presign_ttl_secs() -> u64 {
        u64_of("blob", "presign_ttl_secs")
    }
    pub fn presign_put_ttl_secs() -> u64 {
        u64_of("blob", "presign_put_ttl_secs")
    }
    pub fn put_sign_ttl_secs() -> u64 {
        u64_of("blob", "put_sign_ttl_secs")
    }
}

pub mod bots {
    use super::*;
    pub fn tg_poll_sec() -> u64 {
        u64_of("bots", "tg_poll_sec")
    }
    pub fn retry_pause_ms() -> u64 {
        u64_of("bots", "retry_pause_ms")
    }
    pub fn tg_http_timeout_secs() -> u64 {
        u64_of("bots", "tg_http_timeout_secs")
    }
    pub fn gate_http_timeout_secs() -> u64 {
        u64_of("bots", "gate_http_timeout_secs")
    }
    pub fn guard_backoff_base_ms() -> u64 {
        u64_of("bots", "guard_backoff_base_ms")
    }
    pub fn guard_backoff_cap_ms() -> u64 {
        u64_of("bots", "guard_backoff_cap_ms")
    }
    pub fn guard_healthy_ms() -> u64 {
        u64_of("bots", "guard_healthy_ms")
    }
    pub fn reply_cap_ms() -> u64 {
        u64_of("bots", "reply_cap_ms")
    }
    pub fn reply_poll_ms() -> u64 {
        u64_of("bots", "reply_poll_ms")
    }
    pub fn bot_debounce_ms() -> u64 {
        u64_of("bots", "bot_debounce_ms")
    }
    pub fn session_page_limit() -> usize {
        usize_of("bots", "session_page_limit")
    }
    pub fn session_max_pages() -> usize {
        usize_of("bots", "session_max_pages")
    }
}

pub mod api {
    use super::*;
    pub fn default_project() -> String {
        text("api", "default_project")
    }
    pub fn card_comments() -> usize {
        usize_of("api", "card_comments")
    }
    pub fn section_guard_floor() -> usize {
        usize_of("api", "section_guard_floor")
    }
    pub fn title_max_chars() -> usize {
        usize_of("api", "title_max_chars")
    }
    pub fn person_slug() -> String {
        text("api", "person_slug")
    }
}

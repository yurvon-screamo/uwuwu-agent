//! Типизированный снимок значений рантайма (uwuwu#1798).
//! Единственный источник — загруженный и проверенный `Config`: сервер
//! инициализирует снимок при старте. Сырого TOML и include_str!-шва нет.
//! Глобал остаётся только как транспорт уже типизированных значений в
//! глубинные точки; он не читает носитель — в отличие от снесённого
//! `runtime_cfg`. Тесты инициализируют снимок фикстурой с теми же значениями.

use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct RuntimeValues {
    pub poll_sec: u64,
    pub verify_attempts: usize,
    pub verify_pause_ms: u64,
    pub clean_cap: usize,
    pub spawns_max_per_hour: usize,
    pub sidecar_timeout_ms: u64,
    pub default_project: String,
    pub card_comments: usize,
    pub section_guard_floor: usize,
    pub person_slug: String,
    pub http_timeout_secs: u64,
    pub page_size: usize,
    pub max_pages: usize,
    pub gql_budget_low: u64,
    pub wiki_cache_ttl_secs: u64,
    pub session_page_limit: usize,
    pub session_max_pages: usize,
    pub gate_http_timeout_secs: u64,
    pub tg_poll_sec: u64,
    pub retry_pause_ms: u64,
    pub tg_http_timeout_secs: u64,
    pub guard_backoff_base_ms: u64,
    pub guard_backoff_cap_ms: u64,
    pub guard_healthy_ms: u64,
    pub reply_cap_ms: u64,
    pub reply_poll_ms: u64,
    pub bot_debounce_ms: u64,
    pub semantic_sync_budget: usize,
    pub embed_model: String,
    pub embed_dims: usize,
    pub embed_batch: usize,
    pub connect_secs: u64,
    pub query_total_secs: u64,
    pub batch_total_secs: u64,
    pub sync_backoff_ms: u64,
    pub chunk_chars: usize,
    pub digest_chars: usize,
    pub recent_issues_cap: usize,
    pub query_overfetch_factor: usize,
    pub retention_secs: u64,
    pub slot_session_live_ms: u64,
    pub review_round_cap: u32,
    pub clean_journal_cap: usize,
    pub spawn_cooldown_ms: u64,
    pub stall_silence_ms: u64,
    pub stall_ping_every_ms: u64,
    pub stall_max_pings: u32,
    pub stall_soft_silence_ms: u64,
    pub stall_soft_every_ms: u64,
    pub stall_job_horizon_ms: u64,
    pub probe_degrade_min_rows: usize,
    pub session_lost_escalate_after: u32,
    pub limit_signal_threshold: usize,
    pub limit_signal_cooldown_ms: u64,
    pub analyst_wave_cooldown_ms: u64,
    pub analyst_cycle_limit: u32,
    pub analyst_review_cooldown_ms: u64,
    pub dreamer_idle_ms: u64,
    pub dreamer_day_cap: u32,
    pub cron_dir: String,
    pub cron_run_silence_ms: u64,
    pub cron_late_fire_window_ms: u64,
    pub incident_threshold: usize,
    pub incident_window_ms: u64,
    pub incident_cooldown_ms: u64,
    pub executor_unavailable_threshold: usize,
    pub executor_unavailable_window_ms: u64,
    pub executor_unavailable_cooldown_ms: u64,
    pub task_env_command_budget_ms: u64,
    pub state_cap: usize,
    pub spawn_budget_window_ms: u64,
    pub memory_snapshot_period_ms: u64,
    pub title_max_chars: usize,
    pub goal_gist_glyphs: usize,
    pub post_retention_days: u64,
    pub verify_gql_attempts: usize,
    pub verify_gql_pause_ms: u64,
    pub transport_retry_pause_ms: u64,
    pub transport_retry_attempts: u32,
    pub item_pages: usize,
    pub items_ttl_secs: u64,
    pub meta_ttl_secs: u64,
    pub status_ttl_secs: u64,
    pub snap_cache_ttl_secs: u64,
    pub status_cache_ttl_secs: u64,
    pub gql_backoff_secs: u64,
    pub rest_per_page: usize,
    pub asset_name_max_bytes: usize,
    pub chunk_reply_chars: usize,
    pub user_msg_poll_ms: u64,
    pub stale_update_ms: u64,
    pub poll_limit: usize,
    pub list_limit: usize,
}

static VALUES: OnceLock<RuntimeValues> = OnceLock::new();

/// Инициализация из загруженного конфига. Повторный вызов (тесты) не
/// перезаписывает уже установленный снимок — как и раньше в runtime_cfg.
pub fn init(values: RuntimeValues) {
    let _ = VALUES.set(values);
}

#[cfg(any(test, feature = "test-support"))]
fn get() -> &'static RuntimeValues {
    VALUES.get_or_init(test_values)
}

#[cfg(not(any(test, feature = "test-support")))]
fn get() -> &'static RuntimeValues {
    VALUES
        .get()
        .expect("runtime_values: снимок не инициализирован из Config (uwuwu#1798)")
}

/// Явная фикстурная инициализация в тестах крейтов-потребителей.
/// Первая запись выигрывает — повтор — no-op (детерминированность пинов).
#[cfg(any(test, feature = "test-support"))]
pub fn init_for_test() {
    let _ = VALUES.set(test_values());
}

// Поток-локальный оверрайд: тест видит свои значения, параллельные тесты
// не пересекаются. Гард снимает оверрайд при выходе (в том числе при
// --test-threads=1).
std::thread_local! {
    static OVERRIDE: std::cell::RefCell<Option<RuntimeValues>> = const { std::cell::RefCell::new(None) };
}

pub struct OverrideGuard;

impl Drop for OverrideGuard {
    fn drop(&mut self) {
        OVERRIDE.with(|o| *o.borrow_mut() = None);
    }
}

/// Перекрыть значения снимка в текущем потоке (тест звена и проводки).
pub fn override_for_test(values: RuntimeValues) -> OverrideGuard {
    OVERRIDE.with(|o| *o.borrow_mut() = Some(values));
    OverrideGuard
}

/// Фикстур значений для тестов крейтов-потребителей. Прод её не видит:
/// функция скомпилирована только под cfg(test)/feature test-support.
#[cfg(any(test, feature = "test-support"))]
pub fn test_values() -> RuntimeValues {
    RuntimeValues {
        poll_sec: 180,
        verify_attempts: 3,
        verify_pause_ms: 1000,
        clean_cap: 50,
        spawns_max_per_hour: 10,
        sidecar_timeout_ms: 120_000,
        default_project: "uwuwu".to_string(),
        card_comments: 10,
        section_guard_floor: 1024,
        person_slug: "person/README".to_string(),
        http_timeout_secs: 120,
        page_size: 50,
        max_pages: 20,
        gql_budget_low: 300,
        wiki_cache_ttl_secs: 300,
        session_page_limit: 1000,
        session_max_pages: 100,
        gate_http_timeout_secs: 20,
        tg_poll_sec: 25,
        retry_pause_ms: 10_000,
        tg_http_timeout_secs: 35,
        guard_backoff_base_ms: 30_000,
        guard_backoff_cap_ms: 1_800_000,
        guard_healthy_ms: 600_000,
        reply_cap_ms: 3_600_000,
        reply_poll_ms: 2000,
        bot_debounce_ms: 60_000,
        semantic_sync_budget: 512,
        embed_model: "embeddinggemma-2:740m".to_string(),
        embed_dims: 768,
        embed_batch: 38,
        connect_secs: 2,
        query_total_secs: 15,
        batch_total_secs: 60,
        sync_backoff_ms: 3_600_000,
        chunk_chars: 1200,
        digest_chars: 4000,
        recent_issues_cap: 400,
        query_overfetch_factor: 3,
        retention_secs: 180,
        slot_session_live_ms: 2 * 60 * 60_000,
        review_round_cap: 7,
        clean_journal_cap: 100,
        spawn_cooldown_ms: 15 * 60_000,
        stall_silence_ms: 60 * 60_000,
        stall_ping_every_ms: 2 * 60 * 60_000,
        stall_max_pings: 2,
        stall_soft_silence_ms: 15 * 60_000,
        stall_soft_every_ms: 30 * 60_000,
        stall_job_horizon_ms: 60 * 60_000,
        probe_degrade_min_rows: 5,
        session_lost_escalate_after: 3,
        limit_signal_threshold: 1,
        limit_signal_cooldown_ms: 6 * 60 * 60_000,
        analyst_wave_cooldown_ms: 15 * 60_000,
        analyst_cycle_limit: 3,
        analyst_review_cooldown_ms: 15 * 60_000,
        dreamer_idle_ms: 30 * 60_000,
        dreamer_day_cap: 24,
        cron_dir: "cron".to_string(),
        cron_run_silence_ms: 6 * 60 * 60_000,
        cron_late_fire_window_ms: 24 * 60 * 60_000,
        incident_threshold: 3,
        incident_window_ms: 60 * 60_000,
        incident_cooldown_ms: 60 * 60_000,
        executor_unavailable_threshold: 3,
        executor_unavailable_window_ms: 60 * 60_000,
        executor_unavailable_cooldown_ms: 60 * 60_000,
        task_env_command_budget_ms: 20_000,
        state_cap: 5000,
        spawn_budget_window_ms: 60 * 60_000,
        memory_snapshot_period_ms: 30 * 60_000,
        title_max_chars: 120,
        goal_gist_glyphs: 120,
        post_retention_days: 7,
        verify_gql_attempts: 5,
        verify_gql_pause_ms: 1000,
        transport_retry_pause_ms: 3000,
        transport_retry_attempts: 2,
        item_pages: 10,
        items_ttl_secs: 240,
        meta_ttl_secs: 600,
        status_ttl_secs: 240,
        snap_cache_ttl_secs: 240,
        status_cache_ttl_secs: 60,
        gql_backoff_secs: 300,
        rest_per_page: 100,
        asset_name_max_bytes: 120,
        chunk_reply_chars: 4000,
        user_msg_poll_ms: 3000,
        stale_update_ms: 1_800_000,
        poll_limit: 5,
        list_limit: 10,
    }
}

macro_rules! value {
    ($name:ident, $ty:ty) => {
        pub fn $name() -> $ty {
            if let Some(v) = OVERRIDE.with(|o| o.borrow().as_ref().map(|x| x.$name.clone())) {
                return v;
            }
            get().$name.clone()
        }
    };
}

value!(poll_sec, u64);
value!(verify_attempts, usize);
value!(verify_pause_ms, u64);
value!(clean_cap, usize);
value!(spawns_max_per_hour, usize);
value!(sidecar_timeout_ms, u64);
value!(default_project, String);
value!(card_comments, usize);
value!(section_guard_floor, usize);
value!(person_slug, String);
value!(http_timeout_secs, u64);
value!(page_size, usize);
value!(max_pages, usize);
value!(gql_budget_low, u64);
value!(wiki_cache_ttl_secs, u64);
value!(session_page_limit, usize);
value!(session_max_pages, usize);
value!(gate_http_timeout_secs, u64);
value!(tg_poll_sec, u64);
value!(retry_pause_ms, u64);
value!(tg_http_timeout_secs, u64);
value!(guard_backoff_base_ms, u64);
value!(guard_backoff_cap_ms, u64);
value!(guard_healthy_ms, u64);
value!(reply_cap_ms, u64);
value!(reply_poll_ms, u64);
value!(bot_debounce_ms, u64);
value!(semantic_sync_budget, usize);
value!(embed_model, String);
value!(embed_dims, usize);
value!(embed_batch, usize);
value!(connect_secs, u64);
value!(query_total_secs, u64);
value!(batch_total_secs, u64);
value!(sync_backoff_ms, u64);
value!(chunk_chars, usize);
value!(digest_chars, usize);
value!(recent_issues_cap, usize);
value!(query_overfetch_factor, usize);
value!(retention_secs, u64);
value!(slot_session_live_ms, u64);
value!(review_round_cap, u32);
value!(clean_journal_cap, usize);
value!(spawn_cooldown_ms, u64);
value!(stall_silence_ms, u64);
value!(stall_ping_every_ms, u64);
value!(stall_max_pings, u32);
value!(stall_soft_silence_ms, u64);
value!(stall_soft_every_ms, u64);
value!(stall_job_horizon_ms, u64);
value!(probe_degrade_min_rows, usize);
value!(session_lost_escalate_after, u32);
value!(limit_signal_threshold, usize);
value!(limit_signal_cooldown_ms, u64);
value!(analyst_wave_cooldown_ms, u64);
value!(analyst_cycle_limit, u32);
value!(analyst_review_cooldown_ms, u64);
value!(dreamer_idle_ms, u64);
value!(dreamer_day_cap, u32);
value!(cron_dir, String);
value!(cron_run_silence_ms, u64);
value!(cron_late_fire_window_ms, u64);
value!(incident_threshold, usize);
value!(incident_window_ms, u64);
value!(incident_cooldown_ms, u64);
value!(executor_unavailable_threshold, usize);
value!(executor_unavailable_window_ms, u64);
value!(executor_unavailable_cooldown_ms, u64);
value!(task_env_command_budget_ms, u64);
value!(state_cap, usize);
value!(spawn_budget_window_ms, u64);
value!(memory_snapshot_period_ms, u64);
value!(title_max_chars, usize);
value!(goal_gist_glyphs, usize);
value!(post_retention_days, u64);
value!(verify_gql_attempts, usize);
value!(verify_gql_pause_ms, u64);
value!(transport_retry_pause_ms, u64);
value!(transport_retry_attempts, u32);
value!(item_pages, usize);
value!(items_ttl_secs, u64);
value!(meta_ttl_secs, u64);
value!(status_ttl_secs, u64);
value!(snap_cache_ttl_secs, u64);
value!(status_cache_ttl_secs, u64);
value!(gql_backoff_secs, u64);
value!(rest_per_page, usize);
value!(asset_name_max_bytes, usize);
value!(chunk_reply_chars, usize);
value!(user_msg_poll_ms, u64);
value!(stale_update_ms, u64);
value!(poll_limit, usize);
value!(list_limit, usize);

/// Имена-алиасы для точек, читавших вложенные
/// модули runtime_cfg::search (uwuwu#1798): те же типизированные значения.
pub fn budget() -> usize {
    semantic_sync_budget()
}
pub fn model() -> String {
    embed_model()
}
pub fn dims() -> usize {
    embed_dims()
}
pub fn batch() -> usize {
    embed_batch()
}
pub fn backoff_ms() -> u64 {
    sync_backoff_ms()
}

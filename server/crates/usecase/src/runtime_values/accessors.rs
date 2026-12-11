//! Аксессоры снимка: оверрайд только в тестовых сборках.

use super::get;
#[cfg(any(test, feature = "test-support"))]
use super::OVERRIDE;

macro_rules! value {
    ($name:ident, $ty:ty) => {
        pub fn $name() -> $ty {
            #[cfg(any(test, feature = "test-support"))]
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
value!(db_pool_size, usize);
value!(db_connect_timeout_secs, u64);
value!(db_statement_timeout_ms, u64);
value!(db_lock_timeout_secs, u64);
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
value!(dreamer_max_age_ms, u64);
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
value!(docs_grep_timeout_secs, u64);
value!(docs_grep_deadline_secs, u64);
value!(docs_grep_docs_cap, usize);
value!(docs_grep_text_cap_bytes, usize);
value!(asset_name_max_bytes, usize);
value!(chunk_reply_chars, usize);
value!(user_msg_poll_ms, u64);
value!(stale_update_ms, u64);
value!(poll_limit, usize);
value!(list_limit, usize);
value!(questions_enabled, bool);
value!(questions_round_cap, u32);
value!(questions_ttl_ms, u64);

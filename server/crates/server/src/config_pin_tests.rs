//! uwuwu#1798: компактные пины по всем полям снимка и тестовой фикстуры.
//! Один `assert_eq!` на поле: перестановка или расхождение ловится без
//! многострочных дублей ассертов в основном файле конфига.

use super::Config;

#[test]
fn snapshot_pins_every_field() {
    let mut table: toml::Value = toml::from_str(&super::tests::committed_config()).expect("toml");
    let mut next = 1i64;
    if let Some(obj) = table.as_table_mut() {
        for (section, value) in obj.iter_mut() {
            if !["search", "pipeline", "api", "github", "blob", "bots"].contains(&section.as_str())
            {
                continue;
            }
            if let Some(fields) = value.as_table_mut() {
                for (_, field) in fields.iter_mut() {
                    if field.is_integer() {
                        *field = toml::Value::Integer(next);
                        next += 1;
                    }
                }
            }
        }
    }
    if let Some(g) = table.get_mut("github").and_then(toml::Value::as_table_mut) {
        g.insert("status_ttl_secs".into(), toml::Value::Integer(1_000_013));
        g.insert("items_ttl_secs".into(), toml::Value::Integer(1_000_007));
    }
    let cfg = super::tests::load_text(&toml::to_string(&table).expect("toml")).expect("конфиг");
    let snap = cfg.snapshot();
    assert_eq!(snap.poll_sec, cfg.poll_sec);
    assert_eq!(snap.verify_attempts, cfg.pipeline.verify_attempts);
    assert_eq!(snap.verify_pause_ms, cfg.pipeline.verify_pause_ms);
    assert_eq!(snap.clean_cap, cfg.pipeline.clean_batch_cap);
    assert_eq!(snap.spawns_max_per_hour, cfg.pipeline.spawns_max_per_hour);
    assert_eq!(snap.sidecar_timeout_ms, cfg.pipeline.sidecar_timeout_ms);
    assert_eq!(snap.default_project, cfg.api.default_project.clone());
    assert_eq!(snap.card_comments, cfg.api.card_comments);
    assert_eq!(snap.section_guard_floor, cfg.api.section_guard_floor);
    assert_eq!(snap.person_slug, cfg.api.person_slug.clone());
    assert_eq!(snap.http_timeout_secs, cfg.github.http_timeout_secs);
    assert_eq!(snap.page_size, cfg.github.page_size);
    assert_eq!(snap.max_pages, cfg.github.max_pages);
    assert_eq!(snap.gql_budget_low, cfg.github.gql_budget_low);
    assert_eq!(snap.wiki_cache_ttl_secs, cfg.github.wiki_cache_ttl_secs);
    assert_eq!(snap.session_page_limit, cfg.bots.session_page_limit);
    assert_eq!(snap.session_max_pages, cfg.bots.session_max_pages);
    assert_eq!(snap.gate_http_timeout_secs, cfg.bots.gate_http_timeout_secs);
    assert_eq!(snap.tg_poll_sec, cfg.bots.tg_poll_sec);
    assert_eq!(snap.retry_pause_ms, cfg.bots.retry_pause_ms);
    assert_eq!(snap.tg_http_timeout_secs, cfg.bots.tg_http_timeout_secs);
    assert_eq!(snap.guard_backoff_base_ms, cfg.bots.guard_backoff_base_ms);
    assert_eq!(snap.guard_backoff_cap_ms, cfg.bots.guard_backoff_cap_ms);
    assert_eq!(snap.guard_healthy_ms, cfg.bots.guard_healthy_ms);
    assert_eq!(snap.reply_cap_ms, cfg.bots.reply_cap_ms);
    assert_eq!(snap.reply_poll_ms, cfg.bots.reply_poll_ms);
    assert_eq!(snap.bot_debounce_ms, cfg.bots.bot_debounce_ms);
    assert_eq!(snap.semantic_sync_budget, cfg.search.semantic_sync_budget);
    assert_eq!(snap.embed_model, cfg.search.embed_model.clone());
    assert_eq!(snap.embed_dims, cfg.search.embed_dims);
    assert_eq!(snap.embed_batch, cfg.search.embed_batch);
    assert_eq!(snap.connect_secs, cfg.search.connect_secs);
    assert_eq!(snap.query_total_secs, cfg.search.query_total_secs);
    assert_eq!(snap.batch_total_secs, cfg.search.batch_total_secs);
    assert_eq!(snap.sync_backoff_ms, cfg.search.sync_backoff_ms);
    assert_eq!(snap.chunk_chars, cfg.search.chunk_chars);
    assert_eq!(snap.digest_chars, cfg.search.digest_chars);
    assert_eq!(snap.recent_issues_cap, cfg.search.recent_issues_cap);
    assert_eq!(
        snap.query_overfetch_factor,
        cfg.search.query_overfetch_factor
    );
    assert_eq!(snap.retention_secs, cfg.search.retention_secs);
    assert_eq!(snap.slot_session_live_ms, cfg.pipeline.slot_session_live_ms);
    assert_eq!(snap.review_round_cap, cfg.pipeline.review_round_cap);
    assert_eq!(snap.clean_journal_cap, cfg.pipeline.clean_journal_cap);
    assert_eq!(snap.spawn_cooldown_ms, cfg.pipeline.spawn_cooldown_ms);
    assert_eq!(snap.stall_silence_ms, cfg.pipeline.stall_silence_ms);
    assert_eq!(snap.stall_ping_every_ms, cfg.pipeline.stall_ping_every_ms);
    assert_eq!(snap.stall_max_pings, cfg.pipeline.stall_max_pings);
    assert_eq!(
        snap.stall_soft_silence_ms,
        cfg.pipeline.stall_soft_silence_ms
    );
    assert_eq!(snap.stall_soft_every_ms, cfg.pipeline.stall_soft_every_ms);
    assert_eq!(snap.stall_job_horizon_ms, cfg.pipeline.stall_job_horizon_ms);
    assert_eq!(
        snap.probe_degrade_min_rows,
        cfg.pipeline.probe_degrade_min_rows
    );
    assert_eq!(
        snap.session_lost_escalate_after,
        cfg.pipeline.session_lost_escalate_after
    );
    assert_eq!(
        snap.limit_signal_threshold,
        cfg.pipeline.limit_signal_threshold
    );
    assert_eq!(
        snap.limit_signal_cooldown_ms,
        cfg.pipeline.limit_signal_cooldown_ms
    );
    assert_eq!(
        snap.analyst_wave_cooldown_ms,
        cfg.pipeline.analyst_wave_cooldown_ms
    );
    assert_eq!(snap.analyst_cycle_limit, cfg.pipeline.analyst_cycle_limit);
    assert_eq!(
        snap.analyst_review_cooldown_ms,
        cfg.pipeline.analyst_review_cooldown_ms
    );
    assert_eq!(snap.dreamer_idle_ms, cfg.pipeline.dreamer_idle_ms);
    assert_eq!(snap.cron_dir, cfg.pipeline.cron_dir.clone());
    assert_eq!(snap.cron_run_silence_ms, cfg.pipeline.cron_run_silence_ms);
    assert_eq!(
        snap.cron_late_fire_window_ms,
        cfg.pipeline.cron_late_fire_window_ms
    );
    assert_eq!(snap.incident_threshold, cfg.pipeline.incident_threshold);
    assert_eq!(snap.incident_window_ms, cfg.pipeline.incident_window_ms);
    assert_eq!(snap.incident_cooldown_ms, cfg.pipeline.incident_cooldown_ms);
    assert_eq!(
        snap.executor_unavailable_threshold,
        cfg.pipeline.executor_unavailable_threshold
    );
    assert_eq!(
        snap.executor_unavailable_window_ms,
        cfg.pipeline.executor_unavailable_window_ms
    );
    assert_eq!(
        snap.executor_unavailable_cooldown_ms,
        cfg.pipeline.executor_unavailable_cooldown_ms
    );
    assert_eq!(
        snap.task_env_command_budget_ms,
        cfg.pipeline.task_env_command_budget_ms
    );
    assert_eq!(snap.state_cap, cfg.pipeline.state_cap);
    assert_eq!(
        snap.spawn_budget_window_ms,
        cfg.pipeline.spawn_budget_window_ms
    );
    assert_eq!(
        snap.memory_snapshot_period_ms,
        cfg.pipeline.memory_snapshot_period_ms
    );
    assert_eq!(snap.title_max_chars, cfg.api.title_max_chars);
    assert_eq!(snap.goal_gist_glyphs, cfg.api.goal_gist_glyphs);
    assert_eq!(snap.post_retention_days, cfg.api.post_retention_days);
    assert_eq!(snap.verify_gql_attempts, cfg.github.verify_gql_attempts);
    assert_eq!(snap.verify_gql_pause_ms, cfg.github.verify_gql_pause_ms);
    assert_eq!(
        snap.transport_retry_pause_ms,
        cfg.github.transport_retry_pause_ms
    );
    assert_eq!(
        snap.transport_retry_attempts,
        cfg.github.transport_retry_attempts
    );
    assert_eq!(snap.item_pages, cfg.github.item_pages);
    assert_eq!(snap.items_ttl_secs, cfg.github.items_ttl_secs);
    assert_eq!(snap.meta_ttl_secs, cfg.github.meta_ttl_secs);
    assert_eq!(snap.status_ttl_secs, cfg.github.status_ttl_secs);
    assert_eq!(snap.snap_cache_ttl_secs, cfg.github.snap_cache_ttl_secs);
    assert_eq!(snap.status_cache_ttl_secs, cfg.github.status_cache_ttl_secs);
    assert_eq!(snap.gql_backoff_secs, cfg.github.gql_backoff_secs);
    assert_eq!(snap.rest_per_page, cfg.github.rest_per_page);
    assert_eq!(snap.asset_name_max_bytes, cfg.bots.asset_name_max_bytes);
    assert_eq!(snap.chunk_reply_chars, cfg.bots.chunk_reply_chars);
    assert_eq!(snap.user_msg_poll_ms, cfg.bots.user_msg_poll_ms);
    assert_eq!(snap.stale_update_ms, cfg.bots.stale_update_ms);
    assert_eq!(snap.poll_limit, cfg.bots.poll_limit);
    assert_eq!(snap.list_limit, cfg.bots.list_limit);
    assert_eq!(snap.questions_enabled, cfg.pipeline.questions_enabled);
    assert_eq!(snap.questions_round_cap, cfg.pipeline.questions_round_cap);
    assert_eq!(snap.questions_ttl_ms, cfg.pipeline.questions_ttl_ms);
}

#[test]
fn test_fixture_matches_committed_config() {
    let cfg =
        Config::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.toml"))
            .expect("config.toml");
    let live = cfg.snapshot();
    let fixture = uwuwu_usecase::runtime_values::test_values();
    assert_eq!(fixture.poll_sec, live.poll_sec);
    assert_eq!(fixture.verify_attempts, live.verify_attempts);
    assert_eq!(fixture.verify_pause_ms, live.verify_pause_ms);
    assert_eq!(fixture.clean_cap, live.clean_cap);
    assert_eq!(fixture.spawns_max_per_hour, live.spawns_max_per_hour);
    assert_eq!(fixture.sidecar_timeout_ms, live.sidecar_timeout_ms);
    assert_eq!(fixture.default_project, live.default_project);
    assert_eq!(fixture.card_comments, live.card_comments);
    assert_eq!(fixture.section_guard_floor, live.section_guard_floor);
    assert_eq!(fixture.person_slug, live.person_slug);
    assert_eq!(fixture.http_timeout_secs, live.http_timeout_secs);
    assert_eq!(fixture.page_size, live.page_size);
    assert_eq!(fixture.max_pages, live.max_pages);
    assert_eq!(fixture.gql_budget_low, live.gql_budget_low);
    assert_eq!(fixture.wiki_cache_ttl_secs, live.wiki_cache_ttl_secs);
    assert_eq!(fixture.session_page_limit, live.session_page_limit);
    assert_eq!(fixture.session_max_pages, live.session_max_pages);
    assert_eq!(fixture.gate_http_timeout_secs, live.gate_http_timeout_secs);
    assert_eq!(fixture.tg_poll_sec, live.tg_poll_sec);
    assert_eq!(fixture.retry_pause_ms, live.retry_pause_ms);
    assert_eq!(fixture.tg_http_timeout_secs, live.tg_http_timeout_secs);
    assert_eq!(fixture.guard_backoff_base_ms, live.guard_backoff_base_ms);
    assert_eq!(fixture.guard_backoff_cap_ms, live.guard_backoff_cap_ms);
    assert_eq!(fixture.guard_healthy_ms, live.guard_healthy_ms);
    assert_eq!(fixture.reply_cap_ms, live.reply_cap_ms);
    assert_eq!(fixture.reply_poll_ms, live.reply_poll_ms);
    assert_eq!(fixture.bot_debounce_ms, live.bot_debounce_ms);
    assert_eq!(fixture.semantic_sync_budget, live.semantic_sync_budget);
    assert_eq!(fixture.embed_model, live.embed_model);
    assert_eq!(fixture.embed_dims, live.embed_dims);
    assert_eq!(fixture.embed_batch, live.embed_batch);
    assert_eq!(fixture.connect_secs, live.connect_secs);
    assert_eq!(fixture.query_total_secs, live.query_total_secs);
    assert_eq!(fixture.batch_total_secs, live.batch_total_secs);
    assert_eq!(fixture.sync_backoff_ms, live.sync_backoff_ms);
    assert_eq!(fixture.chunk_chars, live.chunk_chars);
    assert_eq!(fixture.digest_chars, live.digest_chars);
    assert_eq!(fixture.recent_issues_cap, live.recent_issues_cap);
    assert_eq!(fixture.query_overfetch_factor, live.query_overfetch_factor);
    assert_eq!(fixture.retention_secs, live.retention_secs);
    assert_eq!(fixture.slot_session_live_ms, live.slot_session_live_ms);
    assert_eq!(fixture.review_round_cap, live.review_round_cap);
    assert_eq!(fixture.clean_journal_cap, live.clean_journal_cap);
    assert_eq!(fixture.spawn_cooldown_ms, live.spawn_cooldown_ms);
    assert_eq!(fixture.stall_silence_ms, live.stall_silence_ms);
    assert_eq!(fixture.stall_ping_every_ms, live.stall_ping_every_ms);
    assert_eq!(fixture.stall_max_pings, live.stall_max_pings);
    assert_eq!(fixture.stall_soft_silence_ms, live.stall_soft_silence_ms);
    assert_eq!(fixture.stall_soft_every_ms, live.stall_soft_every_ms);
    assert_eq!(fixture.stall_job_horizon_ms, live.stall_job_horizon_ms);
    assert_eq!(fixture.probe_degrade_min_rows, live.probe_degrade_min_rows);
    assert_eq!(
        fixture.session_lost_escalate_after,
        live.session_lost_escalate_after
    );
    assert_eq!(fixture.limit_signal_threshold, live.limit_signal_threshold);
    assert_eq!(
        fixture.limit_signal_cooldown_ms,
        live.limit_signal_cooldown_ms
    );
    assert_eq!(
        fixture.analyst_wave_cooldown_ms,
        live.analyst_wave_cooldown_ms
    );
    assert_eq!(fixture.analyst_cycle_limit, live.analyst_cycle_limit);
    assert_eq!(
        fixture.analyst_review_cooldown_ms,
        live.analyst_review_cooldown_ms
    );
    assert_eq!(fixture.dreamer_idle_ms, live.dreamer_idle_ms);
    assert_eq!(fixture.cron_dir, live.cron_dir);
    assert_eq!(fixture.cron_run_silence_ms, live.cron_run_silence_ms);
    assert_eq!(
        fixture.cron_late_fire_window_ms,
        live.cron_late_fire_window_ms
    );
    assert_eq!(fixture.incident_threshold, live.incident_threshold);
    assert_eq!(fixture.incident_window_ms, live.incident_window_ms);
    assert_eq!(fixture.incident_cooldown_ms, live.incident_cooldown_ms);
    assert_eq!(
        fixture.executor_unavailable_threshold,
        live.executor_unavailable_threshold
    );
    assert_eq!(
        fixture.executor_unavailable_window_ms,
        live.executor_unavailable_window_ms
    );
    assert_eq!(
        fixture.executor_unavailable_cooldown_ms,
        live.executor_unavailable_cooldown_ms
    );
    assert_eq!(
        fixture.task_env_command_budget_ms,
        live.task_env_command_budget_ms
    );
    assert_eq!(fixture.state_cap, live.state_cap);
    assert_eq!(fixture.spawn_budget_window_ms, live.spawn_budget_window_ms);
    assert_eq!(
        fixture.memory_snapshot_period_ms,
        live.memory_snapshot_period_ms
    );
    assert_eq!(fixture.title_max_chars, live.title_max_chars);
    assert_eq!(fixture.goal_gist_glyphs, live.goal_gist_glyphs);
    assert_eq!(fixture.post_retention_days, live.post_retention_days);
    assert_eq!(fixture.verify_gql_attempts, live.verify_gql_attempts);
    assert_eq!(fixture.verify_gql_pause_ms, live.verify_gql_pause_ms);
    assert_eq!(
        fixture.transport_retry_pause_ms,
        live.transport_retry_pause_ms
    );
    assert_eq!(
        fixture.transport_retry_attempts,
        live.transport_retry_attempts
    );
    assert_eq!(fixture.item_pages, live.item_pages);
    assert_eq!(fixture.items_ttl_secs, live.items_ttl_secs);
    assert_eq!(fixture.meta_ttl_secs, live.meta_ttl_secs);
    assert_eq!(fixture.status_ttl_secs, live.status_ttl_secs);
    assert_eq!(fixture.snap_cache_ttl_secs, live.snap_cache_ttl_secs);
    assert_eq!(fixture.status_cache_ttl_secs, live.status_cache_ttl_secs);
    assert_eq!(fixture.gql_backoff_secs, live.gql_backoff_secs);
    assert_eq!(fixture.rest_per_page, live.rest_per_page);
    assert_eq!(fixture.asset_name_max_bytes, live.asset_name_max_bytes);
    assert_eq!(fixture.chunk_reply_chars, live.chunk_reply_chars);
    assert_eq!(fixture.user_msg_poll_ms, live.user_msg_poll_ms);
    assert_eq!(fixture.stale_update_ms, live.stale_update_ms);
    assert_eq!(fixture.poll_limit, live.poll_limit);
    assert_eq!(fixture.list_limit, live.list_limit);
    assert_eq!(fixture.questions_enabled, live.questions_enabled);
    assert_eq!(fixture.questions_round_cap, live.questions_round_cap);
    assert_eq!(fixture.questions_ttl_ms, live.questions_ttl_ms);
}

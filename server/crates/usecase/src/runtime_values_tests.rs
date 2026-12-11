//! uwuwu#1798: поведенческий контракт типизированного снимка.
//! Смена значения ключа меняет результат потребителя без правки кода —
//! оверрайд поток-локальный, гард снимает его при выходе из теста.

use crate::runtime_values::{override_for_test, RuntimeValues};
use crate::{chunk_reply, gist_of};

fn shifted(mut f: impl FnMut(&mut RuntimeValues)) -> impl Drop {
    let mut values = crate::runtime_values::test_values();
    f(&mut values);
    override_for_test(values)
}

#[test]
fn chunk_reply_follows_overridden_limit() {
    let text = "a".repeat(60);
    let base = chunk_reply(&text);
    assert_eq!(base.len(), 1);
    let _guard = shifted(|v| v.chunk_reply_chars = 10);
    let cut = chunk_reply(&text);
    assert!(cut.len() > 1, "уменьшение лимита дробит reply");
    assert!(cut.iter().all(|c| c.chars().count() <= 10));
}

#[test]
fn gist_follows_overridden_glyph_cap() {
    let body = "x".repeat(40);
    let base = gist_of(&body);
    assert_eq!(base.chars().count(), 40);
    let _guard = shifted(|v| v.goal_gist_glyphs = 10);
    let cut = gist_of(&body);
    assert_eq!(cut.chars().count(), 11, "10 глифов plus «…»");
    assert!(cut.ends_with('…'));
}

#[test]
fn override_is_thread_local_and_guard_restores_it() {
    let before = crate::runtime_values::chunk_reply_chars();
    {
        let _guard = shifted(|v| v.chunk_reply_chars = before + 7);
        assert_eq!(crate::runtime_values::chunk_reply_chars(), before + 7);
    }
    assert_eq!(crate::runtime_values::chunk_reply_chars(), before);
}

// Оверрайд каждого поля меняет значение аксессора — доказательство
// «смени ключ → увидь сдвиг» на всём инвентаре (uwuwu#1798).
trait Shift {
    fn shifted(&self) -> Self;
}
impl Shift for usize {
    fn shifted(&self) -> Self {
        self + 1
    }
}
impl Shift for u64 {
    fn shifted(&self) -> Self {
        self + 1
    }
}
impl Shift for u32 {
    fn shifted(&self) -> Self {
        self + 1
    }
}
impl Shift for bool {
    fn shifted(&self) -> Self {
        !*self
    }
}
impl Shift for String {
    fn shifted(&self) -> Self {
        format!("{self}-override")
    }
}

macro_rules! check_field {
    ($field:ident) => {{
        let mut values = crate::runtime_values::test_values();
        values.$field = values.$field.shifted();
        let expected = values.$field.clone();
        let _guard = override_for_test(values);
        assert_eq!(
            crate::runtime_values::$field(),
            expected,
            "поле {} не следует оверрайду",
            stringify!($field)
        );
    }};
}

#[test]
fn every_snapshot_field_follows_override() {
    check_field!(poll_sec);
    check_field!(verify_attempts);
    check_field!(verify_pause_ms);
    check_field!(clean_cap);
    check_field!(spawns_max_per_hour);
    check_field!(sidecar_timeout_ms);
    check_field!(default_project);
    check_field!(card_comments);
    check_field!(section_guard_floor);
    check_field!(person_slug);
    check_field!(http_timeout_secs);
    check_field!(page_size);
    check_field!(max_pages);
    check_field!(gql_budget_low);
    check_field!(session_page_limit);
    check_field!(session_max_pages);
    check_field!(gate_http_timeout_secs);
    check_field!(tg_poll_sec);
    check_field!(retry_pause_ms);
    check_field!(tg_http_timeout_secs);
    check_field!(guard_backoff_base_ms);
    check_field!(guard_backoff_cap_ms);
    check_field!(guard_healthy_ms);
    check_field!(reply_cap_ms);
    check_field!(reply_poll_ms);
    check_field!(bot_debounce_ms);
    check_field!(semantic_sync_budget);
    check_field!(embed_model);
    check_field!(embed_dims);
    check_field!(embed_batch);
    check_field!(connect_secs);
    check_field!(query_total_secs);
    check_field!(batch_total_secs);
    check_field!(sync_backoff_ms);
    check_field!(chunk_chars);
    check_field!(digest_chars);
    check_field!(recent_issues_cap);
    check_field!(query_overfetch_factor);
    check_field!(db_pool_size);
    check_field!(db_connect_timeout_secs);
    check_field!(db_statement_timeout_ms);
    check_field!(db_lock_timeout_secs);
    check_field!(slot_session_live_ms);
    check_field!(review_round_cap);
    check_field!(clean_journal_cap);
    check_field!(spawn_cooldown_ms);
    check_field!(stall_silence_ms);
    check_field!(stall_ping_every_ms);
    check_field!(stall_max_pings);
    check_field!(stall_soft_silence_ms);
    check_field!(stall_soft_every_ms);
    check_field!(stall_job_horizon_ms);
    check_field!(probe_degrade_min_rows);
    check_field!(session_lost_escalate_after);
    check_field!(limit_signal_threshold);
    check_field!(limit_signal_cooldown_ms);
    check_field!(analyst_wave_cooldown_ms);
    check_field!(analyst_cycle_limit);
    check_field!(analyst_review_cooldown_ms);
    check_field!(dreamer_idle_ms);
    check_field!(dreamer_max_age_ms);
    check_field!(cron_dir);
    check_field!(cron_run_silence_ms);
    check_field!(cron_late_fire_window_ms);
    check_field!(incident_threshold);
    check_field!(incident_window_ms);
    check_field!(incident_cooldown_ms);
    check_field!(executor_unavailable_threshold);
    check_field!(executor_unavailable_window_ms);
    check_field!(executor_unavailable_cooldown_ms);
    check_field!(task_env_command_budget_ms);
    check_field!(state_cap);
    check_field!(spawn_budget_window_ms);
    check_field!(memory_snapshot_period_ms);
    check_field!(title_max_chars);
    check_field!(goal_gist_glyphs);
    check_field!(post_retention_days);
    check_field!(verify_gql_attempts);
    check_field!(verify_gql_pause_ms);
    check_field!(transport_retry_pause_ms);
    check_field!(transport_retry_attempts);
    check_field!(item_pages);
    check_field!(items_ttl_secs);
    check_field!(meta_ttl_secs);
    check_field!(status_ttl_secs);
    check_field!(snap_cache_ttl_secs);
    check_field!(status_cache_ttl_secs);
    check_field!(gql_backoff_secs);
    check_field!(rest_per_page);
    check_field!(docs_grep_timeout_secs);
    check_field!(docs_grep_deadline_secs);
    check_field!(docs_grep_docs_cap);
    check_field!(docs_grep_text_cap_bytes);
    check_field!(asset_name_max_bytes);
    check_field!(chunk_reply_chars);
    check_field!(user_msg_poll_ms);
    check_field!(stale_update_ms);
    check_field!(poll_limit);
    check_field!(list_limit);
    check_field!(questions_enabled);
    check_field!(questions_round_cap);
    check_field!(questions_ttl_ms);
}

// Поведение потребителей на изменённом значении ключа (чистые функции и
// доменные политики; наручные вызовы повторяют проводку прод-кода).

#[test]
fn cron_name_follows_overridden_dir() {
    assert_eq!(crate::cron_name("cron/Loop/README"), "Loop");
    let _guard = shifted(|v| v.cron_dir = "jobs".into());
    assert_eq!(crate::cron_name("jobs/Loop/README"), "Loop");
    assert_ne!(crate::cron_name("cron/Loop/README"), "Loop");
}

#[test]
fn asset_name_follows_overridden_byte_cap() {
    let raw = Some("очень-длинное-имя-файла-для-теста.png");
    let kind = crate::bots::MediaKind::Photo;
    let base = crate::bots::normalize_asset_name(raw, kind, "stamp");
    let _guard = shifted(|v| v.asset_name_max_bytes = 12);
    let cut = crate::bots::normalize_asset_name(raw, kind, "stamp");
    assert!(cut.len() < base.len(), "уменьшение лимита урезает имя");
}

#[test]
fn domain_live_window_follows_overridden_key() {
    let sighting = uwuwu_domain::SessionSighting {
        id: "s1".into(),
        directory: "/env/1/repo".into(),
        agent: String::new(),
        outcome: String::new(),
        updated_ms: 10_000_000 - 120_000,
    };
    assert!(uwuwu_domain::sighting_is_live(
        &sighting,
        10_000_000,
        crate::runtime_values::slot_session_live_ms()
    ));
    let _guard = shifted(|v| v.slot_session_live_ms = 1_000);
    assert!(!uwuwu_domain::sighting_is_live(
        &sighting,
        10_000_000,
        crate::runtime_values::slot_session_live_ms()
    ));
}

#[test]
fn review_round_cap_follows_overridden_key() {
    use uwuwu_domain::{review_round_step, ReviewRoundStep, Status};
    let step = || {
        review_round_step(
            Some(Status::ReviewResult),
            Status::InProgress,
            1,
            None,
            crate::runtime_values::review_round_cap(),
        )
    };
    assert!(!matches!(step(), ReviewRoundStep::Count { escalate: true }));
    let _guard = shifted(|v| v.review_round_cap = 1);
    assert!(matches!(step(), ReviewRoundStep::Count { escalate: true }));
}

#[test]
fn spawn_budget_window_follows_overridden_key() {
    let _guard = shifted(|v| v.spawn_budget_window_ms = 1);
    let mut short =
        uwuwu_domain::SpawnBudget::new(2, crate::runtime_values::spawn_budget_window_ms());
    assert!(matches!(
        short.register(0),
        uwuwu_domain::BudgetVerdict::Allowed
    ));
    assert!(
        matches!(short.register(10), uwuwu_domain::BudgetVerdict::Allowed),
        "окно 1 мс истекло — слот свободен"
    );
}

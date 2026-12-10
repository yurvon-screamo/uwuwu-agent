//! Тестерские пины #1798 на process-level: объявленные отклонения от
//! «поведение не меняется» проверяются не вызовом `Config::load`, а тем,
//! что видит пользователь — старт бинарника `uwuwu-server`.
//!
//! Главный путь (живой стенд с типизированным снимком) — `e2e.sh` и
//! `model_alias_stand_e2e`. Здесь — границы старта:
//!   1. лишний ключ обязательной секции — отказ с именем ключа;
//!   2. ноль подключённого ключа — отказ с секцией и ключом;
//!   3. `spawns_max_per_hour = 0` — легальный kill-switch, сервер поднимается.
//!
//! Конфиг — минимальный memory-контур из `toml_port_bind.rs`: ни GitHub,
//! ни LLM, ни внешних портов. Тест не требует `UWUWU_E2E` и гоняется
//! обычным `cargo test` (джоба `rust clippy+test` в ci.yml).

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BASE_CONFIG: &str = r#"mode = "observe"
poll_sec = 3600
port = __PORT__

[hub]
repo = "a/b"
driver = "memory"

[executor]
name = "node-a"
url = "http://127.0.0.1:1"

[executor.model_aliases]
flash = "opencode-go/hy4-flash-free#high"
common = "opencode-go/hy4-flash-free#high"
smart = "zai-coding-plan/glm-5.4#high"

[executor.models]
default = "flash"
developer = "flash"
plan-reviewer = "smart"
code-quality-reviewer = "smart"
tester = "flash"
test-reviewer = "smart"
analyst = "flash"
analyst-reviewer = "smart"
dreamer = "common"

[policy]
cup = 1
peak = { enabled = false, start_min = 0, end_min = 0 }

[[project]]
name = "p"
board = "B"
repo = "a/c"
checkout = "/tmp/co"
env_root = "/tmp/env"

[search]
semantic_sync_budget = 512
embed_model = "embeddinggemma-2:740m"
embed_dims = 768
embed_batch = 38
connect_secs = 2
query_total_secs = 15
batch_total_secs = 60
chunk_chars = 1200
digest_chars = 4000
recent_issues_cap = 400
query_overfetch_factor = 3
retention_secs = 180
sync_backoff_ms = 3600000
[pipeline]
peak_provider = "zai-coding-plan"
sweep_batch_cap = 50
budget_floor = 500
env_gc_batch_cap = 20
env_gc_verdict_deadline_ms = 900000
env_gc_bootstrap_delete_attempts = 3
clean_batch_cap = 50
slot_session_live_ms = 7200000
review_round_cap = 7
clean_journal_cap = 100
spawn_cooldown_ms = 900000
stall_silence_ms = 3600000
stall_ping_every_ms = 7200000
stall_max_pings = 2
stall_soft_silence_ms = 900000
stall_soft_every_ms = 1800000
stall_job_horizon_ms = 3600000
probe_degrade_min_rows = 5
session_lost_escalate_after = 3
limit_signal_threshold = 1
limit_signal_cooldown_ms = 21600000
analyst_wave_cooldown_ms = 900000
analyst_cycle_limit = 3
analyst_review_cooldown_ms = 900000
dreamer_idle_ms = 1800000
cron_dir = "cron"
cron_run_silence_ms = 21600000
cron_late_fire_window_ms = 86400000
incident_threshold = 3
incident_window_ms = 3600000
incident_cooldown_ms = 3600000
executor_unavailable_threshold = 3
executor_unavailable_window_ms = 3600000
executor_unavailable_cooldown_ms = 3600000
task_env_command_budget_ms = 20000
verify_attempts = 3
verify_pause_ms = 1000
state_cap = 5000
spawns_max_per_hour = 10
questions_enabled = false
questions_round_cap = 3
questions_ttl_ms = 21600000
spawn_budget_window_ms = 3600000
memory_snapshot_period_ms = 1800000
sidecar_timeout_ms = 120000
task_env_gc_script = "$HOME/uwuwu-agent/server/ops/task-env-gc.sh"
[api]
default_project = "uwuwu"
card_comments = 10
section_guard_floor = 1024
title_max_chars = 120
goal_gist_glyphs = 120
person_slug = "person/README"
post_retention_days = 7
[github]
http_timeout_secs = 120
page_size = 50
max_pages = 20
verify_gql_attempts = 5
verify_gql_pause_ms = 1000
transport_retry_pause_ms = 3000
transport_retry_attempts = 2
item_pages = 10
items_ttl_secs = 240
meta_ttl_secs = 600
status_ttl_secs = 240
snap_cache_ttl_secs = 240
status_cache_ttl_secs = 60
gql_backoff_secs = 300
wiki_cache_ttl_secs = 300
gql_budget_low = 300
rest_per_page = 100
[blob]
max_bytes = 20971520
presign_ttl_secs = 604800
presign_put_ttl_secs = 300
put_sign_ttl_secs = 60
[bots]
tg_poll_sec = 25
retry_pause_ms = 10000
tg_http_timeout_secs = 35
guard_backoff_base_ms = 30000
guard_backoff_cap_ms = 1800000
guard_healthy_ms = 600000
reply_cap_ms = 3600000
reply_poll_ms = 2000
asset_name_max_bytes = 120
chunk_reply_chars = 4000
bot_debounce_ms = 60000
user_msg_poll_ms = 3000
stale_update_ms = 1800000
session_page_limit = 1000
session_max_pages = 100
gate_http_timeout_secs = 20
poll_limit = 5
list_limit = 10
"#;

/// Каталог прогона убирается и при красном тесте (паника) — системный temp
/// не замусоривается.
struct RunDir(PathBuf);

impl RunDir {
    fn new(tag: &str) -> Self {
        // Уникальный индекс: тесты одного бинарника идут параллельно, общий
        // tag с pid дал бы гонку за каталог между refusal-пробами.
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "config-startup-{tag}-{}-{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("каталог прогона создан");
        Self(path)
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .expect("bind :0")
        .local_addr()
        .expect("local_addr")
        .port()
}

/// Подготовить конфиг: базовый memory-контур с одной правкой теста.
fn write_config(dir: &Path, edit: impl FnOnce(String) -> String) -> (PathBuf, u16) {
    let port = free_port();
    let text = BASE_CONFIG.replace("__PORT__", &port.to_string());
    let path = dir.join("config.toml");
    fs::write(&path, edit(text)).expect("конфиг записан");
    (path, port)
}

fn spawn_server(dir: &Path, config: &Path, stdout: &Path, stderr: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_uwuwu-server"))
        .current_dir(dir)
        .env_remove("PORT")
        .env_remove("UWUWU_SPAWNS_MAX_PER_HOUR")
        .env("UWUWU_SERVER_CONFIG", config)
        .env("GH_TOKEN", "test")
        .env("UWUWU_SERVER_BEARER", "test")
        .env("UWUWU_OPENCODE_PASSWORD", "mockpass")
        .stdout(Stdio::from(
            fs::File::create(stdout).expect("stdout-лог открыт"),
        ))
        .stderr(Stdio::from(
            fs::File::create(stderr).expect("stderr-лог открыт"),
        ))
        .spawn()
        .expect("сервер спавнен")
}

/// Отказ до слушателя: ждём выхода, читаем диагноз из stderr.
fn refused_start(tag: &str, edit: impl FnOnce(String) -> String, expected: &str) -> String {
    let dir = RunDir::new(tag);
    let (config, _port) = write_config(&dir.0, edit);
    let stderr = dir.0.join("stderr.log");
    let mut child = spawn_server(&dir.0, &config, &dir.0.join("stdout.log"), &stderr);

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("статус ребёнка") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            child.kill().expect("ребёнок убит по таймауту");
            child.wait().expect("ребёнок дождался");
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let diagnostic = fs::read_to_string(&stderr).expect("stderr прочитан");
    assert!(
        status.is_some_and(|s| !s.success()),
        "сервер должен отказать в старте, статус: {status:?}, stderr: {diagnostic}"
    );
    assert!(
        diagnostic.contains(expected),
        "отказ должен называть '{expected}', stderr: {diagnostic}"
    );
    diagnostic
}

#[test]
fn extra_key_in_required_section_refuses_start_naming_the_key() {
    refused_start(
        "extra",
        |src| {
            src.replace(
                "sweep_batch_cap = 50",
                "sweep_batch_cap = 50\nuwuwu_tester_extra = 1",
            )
        },
        "uwuwu_tester_extra",
    );
}

#[test]
fn zero_connected_key_refuses_start_naming_section_and_key() {
    refused_start(
        "zero",
        |src| src.replace("chunk_chars = 1200", "chunk_chars = 0"),
        "[search] chunk_chars",
    );
}

#[test]
fn zero_spawns_cap_starts_server_as_a_legal_kill_switch() {
    let dir = RunDir::new("kill-switch");
    let (config, port) = write_config(&dir.0, |src| {
        src.replace("spawns_max_per_hour = 10", "spawns_max_per_hour = 0")
    });
    let stdout = dir.0.join("stdout.log");
    let stderr = dir.0.join("stderr.log");
    let mut child = spawn_server(&dir.0, &config, &stdout, &stderr);

    let bind_line = format!("\"event\":\"http.listening\",\"port\":{port}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut listening = false;
    while Instant::now() < deadline {
        if fs::read_to_string(&stdout).is_ok_and(|log| log.contains(&bind_line)) {
            listening = true;
            break;
        }
        if child.try_wait().expect("статус ребёнка").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = fs::read_to_string(&stdout).unwrap_or_default();
    let err = fs::read_to_string(&stderr).unwrap_or_default();
    assert!(
        listening,
        "kill-switch 0 должен поднимать сервер: http.listening нет, stdout: {log}, stderr: {err}"
    );
    child.kill().expect("сервер остановлен");
    child.wait().expect("сервер дождался");
}

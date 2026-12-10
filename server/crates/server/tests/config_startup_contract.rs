//! Тестерские пины #1798 на process-level: объявленные отклонения от
//! «поведение не меняется» проверяются не вызовом `Config::load`, а тем,
//! что видит пользователь — старт бинарника `uwuwu-server`.
//!
//! Главный путь (живой стенд с типизированным снимком) — `e2e.sh` и
//! `model_alias_stand_e2e`. Здесь — границы старта:
//!   1. лишний ключ обязательной секции и секции `[executor]` — отказ
//!      с именем ключа;
//!   2. ноль подключённого ключа — отказ с секцией и ключом;
//!   3. `spawns_max_per_hour = 0` — легальный kill-switch, сервер поднимается.
//!
//! Конфиг — минимальный memory-контур: ни GitHub, ни LLM, ни внешних
//! портов. Обязательные секции и карты моделей берутся из общего носителя
//! `tests/common` — третьей копии прод-значений в этом файле нет. Тест не
//! требует `UWUWU_E2E` и гоняется обычным `cargo test` (джоба
//! `rust clippy+test` в ci.yml).

mod common;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Базовый memory-контур: локальная часть (режим, хуб, executor, проект)
/// плюс общий носитель секций и карт моделей.
fn base_config(port: u16) -> String {
    let mut text = String::new();
    text.push_str("mode = \"observe\"\npoll_sec = 3600\nport = ");
    text.push_str(&port.to_string());
    text.push_str(
        "\n\n[hub]\nrepo = \"a/b\"\ndriver = \"memory\"\n\n[executor]\nname = \"node-a\"\nurl = \"http://127.0.0.1:1\"\n",
    );
    text.push_str(common::DEFAULT_MODELS);
    text.push_str(
        "\n[policy]\ncup = 1\npeak = { enabled = false, start_min = 0, end_min = 0 }\n\n[[project]]\nname = \"p\"\nboard = \"B\"\nrepo = \"a/c\"\ncheckout = \"/tmp/co\"\nenv_root = \"/tmp/env\"\n",
    );
    text.push_str(common::RUNTIME_CFG);
    text
}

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

/// Сервер гасится и ожидается даже при панике на ассерте: иначе ребёнок
/// живёт после смерти тестового бинарника (тест-ревью, Common-3).
struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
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
/// Правка обязана изменить текст — иначе тест зелёный зря (Common-1).
fn write_config(dir: &Path, edit: impl FnOnce(String) -> String) -> (PathBuf, u16, String) {
    let port = free_port();
    let base = base_config(port);
    let text = edit(base.clone());
    assert_ne!(
        text, base,
        "правка конфига не применилась — тест был бы зелёным зря"
    );
    let path = dir.join("config.toml");
    fs::write(&path, &text).expect("конфиг записан");
    (path, port, text)
}

fn spawn_server(dir: &Path, config: &Path, stdout: &Path, stderr: &Path) -> ServerGuard {
    ServerGuard(
        Command::new(env!("CARGO_BIN_EXE_uwuwu-server"))
            .current_dir(dir)
            // Уровень лога и state задаются явно: унаследованный RUST_LOG=warn
            // скрыл бы http.listening, общее окружение могло бы подменить
            // режим, исполнителя и живые пробники (Common-2).
            .env_remove("PORT")
            .env_remove("UWUWU_SPAWNS_MAX_PER_HOUR")
            .env_remove("UWUWU_SERVER_MODE")
            .env_remove("UWUWU_EXECUTOR_URL")
            .env_remove("UWUWU_EMBED_URL")
            .env_remove("UWUWU_MOCK_SEED")
            .env_remove("UWUWU_MOCK_DOCS")
            .env("RUST_LOG", "info")
            .env("UWUWU_SERVER_CONFIG", config)
            .env("UWUWU_SERVER_STATE", dir.join("state.json"))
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
            .expect("сервер спавнен"),
    )
}

/// Отказ до слушателя: ждём выхода, читаем диагноз из stderr.
fn refused_start(tag: &str, edit: impl FnOnce(String) -> String, expected: &str) {
    let dir = RunDir::new(tag);
    let (config, _port, _text) = write_config(&dir.0, edit);
    let stderr = dir.0.join("stderr.log");
    let mut guard = spawn_server(&dir.0, &config, &dir.0.join("stdout.log"), &stderr);

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = guard.0.try_wait().expect("статус ребёнка") {
            break Some(status);
        }
        if Instant::now() >= deadline {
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
fn extra_key_in_executor_section_refuses_start_naming_the_key() {
    refused_start(
        "executor-extra",
        |src| {
            src.replace(
                "[executor]\nname = \"node-a\"",
                "[executor]\nuwuwu_tester_executor_extra = 1\nname = \"node-a\"",
            )
        },
        "uwuwu_tester_executor_extra",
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
    let (config, port, text) = write_config(&dir.0, |src| {
        src.replace("spawns_max_per_hour = 10", "spawns_max_per_hour = 0")
    });
    assert!(
        text.contains("spawns_max_per_hour = 0") && !text.contains("spawns_max_per_hour = 10"),
        "kill-switch не записан в конфиг, тест зелёный зря"
    );
    let stdout = dir.0.join("stdout.log");
    let stderr = dir.0.join("stderr.log");
    let mut guard = spawn_server(&dir.0, &config, &stdout, &stderr);

    let bind_line = format!("\"event\":\"http.listening\",\"port\":{port}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut listening = false;
    while Instant::now() < deadline {
        if fs::read_to_string(&stdout).is_ok_and(|log| log.contains(&bind_line)) {
            listening = true;
            break;
        }
        if guard.0.try_wait().expect("статус ребёнка").is_some() {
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
}

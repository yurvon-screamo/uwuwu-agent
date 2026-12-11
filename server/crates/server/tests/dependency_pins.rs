//! Тесты RUSTSEC-2026-0592 (задача #1509) для транзитивного `url`:
//! - офлайн-пин читает закоммиченный `server/Cargo.lock` и требует, чтобы
//!   КАЖДАЯ копия `url` была >= 2.5.9 (численно, пре-релиз ниже релиза);
//! - живой приёмочный тест под `UWUWU_E2E=1` гоняет `cargo audit --file`
//!   и требует отсутствия RUSTSEC-2026-0592 в выдаче.
//!
//! На 2.5.8 `Url::origin()` переполняет стек на вложенных `blob:` URL.
//! Офлайн-пин детерминирован и не требует базы адвизориев: он ловит откат
//! версии, но не сдвиг самого адвизори. Живой гейт держат ручной прогон
//! и ночной аудит из постановки; в `ci.yml` шага `cargo audit` НЕТ
//! (там fmt, clippy, test, qlty).
//!
//! Запуск:
//!   cargo test -p uwuwu-server --test dependency_pins
//!   UWUWU_E2E=1 cargo test -p uwuwu-server --test dependency_pins -- --nocapture

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const ADVISORY: &str = "RUSTSEC-2026-0592";
const MIN_VERSION: (u64, u64, u64) = (2, 5, 9);
const AUDIT_TIMEOUT: Duration = Duration::from_secs(300);

/// Путь к workspace-lockfile: CARGO_MANIFEST_DIR = server/crates/server.
fn lockfile_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("Cargo.lock")
}

/// Первое поле `key = "..."` в блоке записи lockfile.
fn field(block: &str, key: &str) -> Option<String> {
    let prefix = format!("{key} = \"");
    block.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix('"'))
            .map(str::to_owned)
    })
}

/// Все версии пакета в lockfile: дубли должны быть пропатчены все.
fn locked_versions(package: &str) -> Vec<String> {
    let lock = lockfile_path();
    let text = std::fs::read_to_string(&lock)
        .unwrap_or_else(|e| panic!("не прочитан {}: {e}", lock.display()));
    let versions: Vec<String> = text
        .split("[[package]]")
        .filter(|block| field(block, "name").as_deref() == Some(package))
        .map(|block| {
            field(block, "version").unwrap_or_else(|| {
                panic!("у пакета {package} нет поля version в {}", lock.display())
            })
        })
        .collect();
    assert!(
        !versions.is_empty(),
        "пакет {package} не найден в {}",
        lock.display()
    );
    versions
}

/// Semver-порядок относительно версии-релиза: build-метаданные (`+…`) не
/// влияют на порядок, пре-релиз (`-rc.1`) ниже того же `major.minor.patch`.
fn version_at_least(version: &str, min: (u64, u64, u64)) -> bool {
    let without_build = version.split('+').next().unwrap_or(version);
    let (core, prerelease) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let take = |n: &str| -> u64 {
        let digits: String = n.chars().take_while(char::is_ascii_digit).collect();
        digits
            .parse()
            .unwrap_or_else(|_| panic!("неверная версия: {version}"))
    };
    let actual = (
        take(parts.next().unwrap_or_default()),
        take(parts.next().unwrap_or_default()),
        take(parts.next().unwrap_or_default()),
    );
    if actual == min {
        prerelease.is_none()
    } else {
        actual > min
    }
}

#[test]
fn url_is_not_vulnerable_to_rustsec_2026_0592() {
    for version in locked_versions("url") {
        assert!(
            version_at_least(&version, MIN_VERSION),
            "url {version} в server/Cargo.lock уязвим ({ADVISORY}); нужен >= 2.5.9"
        );
    }
}

/// Команда с таймаутом: exit≠0 не ошибка — `cargo audit` возвращает 1, когда
/// нашёл уязвимости, и кладёт полный отчёт в stdout. Оба потока читаются
/// параллельно: большой JSON иначе забивает pipe и child висит до таймаута.
fn run_with_timeout(cmd: &mut Command) -> std::process::Output {
    use std::io::Read;
    use std::sync::mpsc;

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("не удалось запустить cargo audit: {e}"));
    let mut stdout_pipe = child.stdout.take().expect("stdout pipe");
    let mut stderr_pipe = child.stderr.take().expect("stderr pipe");
    let (tx_out, rx_out) = mpsc::channel();
    let (tx_err, rx_err) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        let _ = tx_out.send(buf);
    });
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        let _ = tx_err.send(buf);
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= AUDIT_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("cargo audit превысил таймаут {AUDIT_TIMEOUT:?}");
                }
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) => panic!("cargo audit: {e}"),
        }
    };
    std::process::Output {
        status,
        stdout: rx_out.recv().unwrap_or_default(),
        stderr: rx_err.recv().unwrap_or_default(),
    }
}

#[test]
fn live_cargo_audit_has_no_rustsec_2026_0592() {
    if std::env::var("UWUWU_E2E").ok().as_deref() != Some("1") {
        println!("e2e выключен: UWUWU_E2E=1 для живого cargo audit");
        return;
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    // Честный пропуск без инструмента, а не «аудит зелёный».
    if !Command::new(&cargo)
        .args(["audit", "--version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        println!("cargo-audit не установлен — живой аудит пропущен");
        return;
    }

    // Без --no-fetch: база адвизориев обновляется, кэш не должен протухнуть.
    let mut cmd = Command::new(&cargo);
    cmd.args([
        "audit",
        "--file",
        lockfile_path().to_str().expect("путь lockfile — UTF-8"),
        "--json",
    ]);
    let output = run_with_timeout(&mut cmd);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "cargo audit не выдал JSON ({e}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let list = report["vulnerabilities"]["list"]
        .as_array()
        .unwrap_or_else(|| panic!("в выдаче cargo audit нет vulnerabilities.list: {stdout}"));
    let hits: Vec<&Value> = list
        .iter()
        .filter(|v| v["advisory"]["id"].as_str() == Some(ADVISORY))
        .collect();
    assert!(
        hits.is_empty(),
        "живой cargo audit нашёл {ADVISORY}: {hits:?}"
    );
}

/// Пин среза #2216: LanceDB вырезан целиком — пакета lancedb нет ни в
/// lockfile, ни, как следствие, в дереве зависимостей прод-бинаря.
#[test]
fn lancedb_absent_from_lockfile() {
    let lock = lockfile_path();
    let text = std::fs::read_to_string(&lock)
        .unwrap_or_else(|e| panic!("не прочитан {}: {e}", lock.display()));
    assert!(
        !text.contains("name = \"lancedb\""),
        "lancedb вернулся в Cargo.lock — LanceDB обязан оставаться вырезанным (uwuwu#2216)"
    );
}

/// Корень репозитория от манифеста server/crates/server.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
}

/// Пин среза #2216 (секция «Проверка» тела задачи): protoc ушёл вместе
/// с lance-деревом — ни в Dockerfile, ни в CI его больше нет. Комментарий
/// строки (от первого # до конца: и полнострочный, и хвостовой) не
/// считается: слово в комментарии — не шаг установки protoc.
#[test]
fn protoc_absent_from_dockerfile_and_ci() {
    for rel in ["server/Dockerfile", ".github/workflows/ci.yml"] {
        let path = repo_root().join(rel);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("не прочитан {}: {e}", path.display()));
        let offending: Vec<&str> = text
            .lines()
            .map(|line| line.split('#').next().unwrap_or(line))
            .filter(|code| code.contains("protoc"))
            .collect();
        assert!(
            offending.is_empty(),
            "protoc вернулся в {rel} (шаги вне комментариев): {offending:?} — LanceDB обязан оставаться вырезанным (uwuwu#2216)"
        );
    }
}

/// Рекурсивно собирает .rs-файлы каталога.
fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("не прочитан каталог {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("запись каталога").path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Пин среза #2216: прод-реализаций WikiRepo ровно две известные —
/// PostgresWiki (боевой носитель, postgres_wiki.rs) и MemoryHub
/// (memory-стенд, mockhub.rs; записан квалифицированно —
/// `impl uwuwu_usecase::WikiRepo for MemoryHub`). Сканируем «WikiRepo for»
/// и имя типа за ним на тексте со схлопнутыми пробельными символами:
/// квалифицированная форма и заголовок, разорванный переносом строки
/// (rustfmt кладёт «for <Type>» на следующую строку у длинных имён),
/// не должны проскальзывать.
/// Тестовые заглушки в *_tests.rs и test_support.rs не считаются.
#[test]
fn single_production_wiki_repo_impl() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs(&src, &mut files);
    let mut hits: Vec<String> = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if name.ends_with("_tests.rs") || name == "test_support.rs" {
            continue;
        }
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("не прочитан {}: {e}", path.display()));
        // Схлопываем пробелы: разрыв заголовка impl переносом строки не прячет реализацию.
        let text: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        for (offset, _) in text.match_indices("WikiRepo for") {
            let tail = text[offset + "WikiRepo for".len()..].trim_start();
            let ty: String = tail
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            hits.push(format!("{name}:{ty}"));
        }
    }
    hits.sort();
    assert_eq!(
        hits,
        vec![
            "mockhub.rs:MemoryHub".to_string(),
            "postgres_wiki.rs:PostgresWiki".to_string()
        ],
        "прод-реализации WikiRepo обязаны быть ровно PostgresWiki и MemoryHub (в своих файлах), найдены: {hits:?}"
    );
}

/// Пин среза #2216 (NFT-3): носители вики и поиска не ходят в сеть —
/// ни HTTP-клиента, ни GitHub API в PostgresWiki и PgSemanticBackend.
#[test]
fn postgres_wiki_and_backend_have_no_network_calls() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for rel in ["wiki/postgres_wiki.rs", "search/pg_backend.rs"] {
        let path = src.join(rel);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("не прочитан {}: {e}", path.display()));
        for forbidden in ["reqwest", "api.github.com"] {
            assert!(
                !text.contains(forbidden),
                "{rel} содержит «{forbidden}» — носитель вики/поиска обязан работать только по SQL (uwuwu#2216, NFT-3)"
            );
        }
    }
}

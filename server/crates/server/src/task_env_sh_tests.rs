//! Интеграционные тесты `server/ops/task-env.sh` (subprocess-граница
//! bash+git). Скрипт — детерминированная механика env-ворктри фабрики
//! (ADR-041): worktree от origin-базы мастер-чекаута (base-резолв
//! origin/HEAD || origin/master || origin/main), ветка work/task-<row>,
//! схема ~/agents-env/<row>/{repo,scratch,logs}. #1333 не менял скрипт —
//! тесты защищают контракт, на который лег перевод носителей (В2/Т1):
//! env-ворктри несёт код носителя, а не каркас.
//! Фикстура — локальный bare-origin + клон-«носитель» во временных
//! каталогах: живых внешних ресурсов нет, CI-безопасно.

use std::path::{Path, PathBuf};
use std::process::Command;

// Резолв bash для task_env-тестов (uwuwu#2561): на Windows нативный спавн
// по голому имени находит WSL-заглушку System32/bash.exe раньше Git Bash
// (порядок поиска CreateProcess). Приоритет: env UWUWU_TEST_BASH →
// известные пути Git Bash (только существующий файл) → bare `bash`.
// Чистый выбор без ОС-зависимостей: env-значение, кандидаты и предикат
// существования — входом; cfg(windows) строит только список кандидатов
// у вызывающего (resolve_bash), поэтому пины работают и на Linux.
// Копия механизма #2511: эталон — `tests/size_limits.rs`, здесь локальная
// копия, потому что крейт — только [[bin]] и tests/common bin-тестам
// недоступен; расхождение копий ловят идентичные пины в обоих файлах.
#[derive(Debug, PartialEq)]
enum BashPick {
    Cmd(String),
    Skip(String),
}

fn pick_bash(
    env_bash: Option<&str>,
    candidates: &[String],
    is_windows: bool,
    exists: &dyn Fn(&str) -> bool,
) -> BashPick {
    if let Some(v) = env_bash.filter(|s| !s.is_empty()) {
        return BashPick::Cmd(v.to_string());
    }
    for c in candidates {
        if exists(c) {
            return BashPick::Cmd(c.clone());
        }
    }
    if is_windows {
        BashPick::Skip(
            "нет рабочего bash: UWUWU_TEST_BASH не задан, Git Bash по известным путям не найден (bare bash на Windows — WSL-заглушка System32)"
                .into(),
        )
    } else {
        BashPick::Cmd("bash".into())
    }
}

fn git_bash_candidates(
    program_files: Option<String>,
    program_files_x86: Option<String>,
    local_appdata: Option<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for base in [program_files, program_files_x86] {
        if let Some(b) = base.filter(|s| !s.is_empty()) {
            out.push(format!("{b}\\Git\\bin\\bash.exe"));
        }
    }
    if let Some(b) = local_appdata.filter(|s| !s.is_empty()) {
        out.push(format!("{b}\\Programs\\Git\\bin\\bash.exe"));
    }
    out
}

fn resolve_bash() -> BashPick {
    #[cfg(windows)]
    let candidates = git_bash_candidates(
        std::env::var("ProgramFiles").ok(),
        std::env::var("ProgramFiles(x86)").ok(),
        std::env::var("LOCALAPPDATA").ok(),
    );
    #[cfg(not(windows))]
    let candidates: Vec<String> = Vec::new();
    pick_bash(
        std::env::var("UWUWU_TEST_BASH").ok().as_deref(),
        &candidates,
        cfg!(windows),
        &|p| Path::new(p).is_file(),
    )
}

// Expect-вариант для хелперов спавна: после пробы skip_if_no_bash в начале
// теста резолв скипнуть не может; скип здесь — пропуск пробы, громкая
// паника, а не тихий уход в WSL-заглушку.
fn bash_cmd() -> (String, Command) {
    match resolve_bash() {
        BashPick::Cmd(p) => {
            let cmd = Command::new(&p);
            (p, cmd)
        }
        BashPick::Skip(reason) => {
            panic!("bash не зарезолвился (проба skip_if_no_bash пропущена): {reason}")
        }
    }
}

// Проба в начале теста: True = тест скипнут с напечатанной причиной
// (в дефолтном прогоне libtest stderr прячет — скип виден с `-- --nocapture`).
fn skip_if_no_bash() -> bool {
    match resolve_bash() {
        BashPick::Cmd(_) => false,
        BashPick::Skip(reason) => {
            eprintln!("SKIP task_env-тест (#2561): {reason}");
            true
        }
    }
}

#[test]
fn bash_pick_priority_pins() {
    let cands = vec!["C:\\a\\bash.exe".to_string(), "C:\\b\\bash.exe".to_string()];
    let only_a = |p: &str| p.contains("\\a\\");
    // 1: заданный env выигрывает у существующего кандидата.
    assert_eq!(
        pick_bash(Some("/opt/mybash"), &cands, true, &only_a),
        BashPick::Cmd("/opt/mybash".into())
    );
    // Пустой env = отсутствует: дальше по приоритету.
    assert_eq!(
        pick_bash(Some(""), &cands, true, &only_a),
        BashPick::Cmd(cands[0].clone())
    );
    // 2: первый существующий кандидат; несуществующие пропускаются.
    let only_b = |p: &str| p.contains("\\b\\");
    assert_eq!(
        pick_bash(None, &cands, true, &only_b),
        BashPick::Cmd(cands[1].clone())
    );
    // Windows без env и без существующего кандидата — SKIP с причиной.
    match pick_bash(None, &cands, true, &|_| false) {
        BashPick::Skip(reason) => {
            assert!(reason.contains("UWUWU_TEST_BASH"), "{reason}");
            assert!(reason.contains("Git Bash"), "{reason}");
        }
        other => panic!("ожидался Skip, вышло {other:?}"),
    }
    // 3: не-Windows без env и кандидатов — прежний bare `bash`.
    assert_eq!(
        pick_bash(None, &cands, false, &|_| false),
        BashPick::Cmd("bash".into())
    );
    // Края пустых входов: Windows с пустым списком кандидатов — SKIP,
    // не bare bash; пустой env без кандидатов не-Windows — bare `bash`;
    // заданный env выигрывает и без кандидатов на Windows.
    assert!(matches!(
        pick_bash(None, &[], true, &|_| false),
        BashPick::Skip(_)
    ));
    assert_eq!(
        pick_bash(Some(""), &[], false, &|_| true),
        BashPick::Cmd("bash".into())
    );
    assert_eq!(
        pick_bash(Some("/opt/mybash"), &[], true, &|_| false),
        BashPick::Cmd("/opt/mybash".into())
    );
}

#[test]
fn git_bash_candidates_shape() {
    let got = git_bash_candidates(Some("C:\\PF".into()), None, Some("C:\\LA".into()));
    assert_eq!(
        got,
        vec![
            "C:\\PF\\Git\\bin\\bash.exe".to_string(),
            "C:\\LA\\Programs\\Git\\bin\\bash.exe".to_string()
        ]
    );
    assert!(git_bash_candidates(None, Some(String::new()), None).is_empty());
    // Пустая база PF пропускается, PF(x86) на своём месте одна.
    assert_eq!(
        git_bash_candidates(Some(String::new()), Some("C:\\PF86".into()), None),
        vec!["C:\\PF86\\Git\\bin\\bash.exe".to_string()]
    );
    // Порядок контракта: PF → PF(x86) → LOCALAPPDATA (все три заданы).
    let all = git_bash_candidates(
        Some("C:\\PF".into()),
        Some("C:\\PF86".into()),
        Some("C:\\LA".into()),
    );
    assert_eq!(
        all,
        vec![
            "C:\\PF\\Git\\bin\\bash.exe".to_string(),
            "C:\\PF86\\Git\\bin\\bash.exe".to_string(),
            "C:\\LA\\Programs\\Git\\bin\\bash.exe".to_string()
        ]
    );
}

// Пин подключения (uwuwu#2561, фаза тестера; усилен по ревью тестов):
// пины чистой логики выше зелёны даже при возврате bare-спавна — на Linux
// такой откат невидим, краснеет только Windows-нода (класс #2511). Пин
// держит само подключение: каждая из трёх точек спавна вызывает
// expect-хелпер резолвера, а сам хелпер спавнит через разрешённый путь.
// Все иглы собраны из фрагментов, чтобы пин не поддерживал себя сам:
// ни одна проверяемая строка не встречается в этом тесте дословно.
#[test]
fn task_env_tests_have_no_bare_bash_spawn() {
    // Arrange
    fn region<'a>(src: &'a str, start: &str) -> &'a str {
        let i = src
            .find(start)
            .unwrap_or_else(|| panic!("не найден регион: {start}"));
        let rest = &src[i..];
        match rest[1..].find("\nfn ") {
            Some(j) => &rest[..j + 1],
            None => rest,
        }
    }
    let src_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/task_env_sh_tests.rs");
    let src = std::fs::read_to_string(&src_path)
        .unwrap_or_else(|e| panic!("не читается {}: {e}", src_path.display()));
    let q = '"';
    let bare = format!("Command::new({q}bash{q})");
    let resolved_spawn = format!("Command::new(&{})", "p");
    let helper_call = format!("{}_{}()", "bash", "cmd");

    // Act + Assert: каноническая bare-форма по файлу отсутствует (прежняя
    // проверка ревью сохранена), хелпер спавнит через разрешённый путь,
    // и каждая точка спавна проходит через хелпер — нелитеральный возврат
    // bare-спавна в точку роняет третью проверку, возврат внутри хелперa —
    // вторую.
    assert!(
        !src.contains(&bare),
        "найден bare-спавн bash по голому имени: точки спавна обязаны идти через резолвер (#2511)"
    );
    assert!(
        region(&src, &format!("fn {}", helper_call)).contains(&resolved_spawn),
        "хелпер резолвера не спавнит через разрешённый путь: в теле хелпера потерян спавн по разрешённому пути"
    );
    for start in [
        format!("fn {}(", "run_task_env"),
        format!("fn {}(", "run_installer"),
        format!(
            "fn {}",
            "size_limits_installer_fails_loudly_naming_both_paths_when_no_driver_executable"
        ),
    ] {
        assert!(
            region(&src, &start).contains(&helper_call),
            "точка спавна не проходит через хелпер резолвера: {start}"
        );
    }
}

fn script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/task-env.sh")
}

fn git_out(dir: &Path, args: &[&str]) -> (String, String) {
    let out = Command::new("git")
        .arg("-c")
        .arg("user.email=test@local")
        .arg("-c")
        .arg("user.name=test")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git вызывается");
    assert!(
        out.status.success(),
        "git {args:?} упал: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

struct Fixture {
    root: PathBuf,
    carrier: PathBuf,
}

/// Носитель кода: bare-origin + клон с маркерным коммитом на master.
fn fixture() -> Fixture {
    // Корень теста выдаётся атомарно: create_dir отказывает на занятом имени,
    // поэтому совпадение меток у параллельных тестов не даёт общего корня.
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let root = loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("часы идут")
            .as_nanos();
        let candidate = base.join(format!("uwuwu-task-env-test-{pid}-{nanos}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => panic!("tmp корень не создан: {err}"),
        }
    };
    let bare = root.join("origin.git");
    git_out(
        &root,
        &[
            "init",
            "--bare",
            "-b",
            "master",
            bare.to_str().expect("utf8"),
        ],
    );
    let carrier = root.join("carrier");
    git_out(
        &root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            carrier.to_str().expect("utf8"),
        ],
    );
    std::fs::write(
        carrier.join("carrier-marker.txt"),
        "real code carrier (#1333 probe fixture)\n",
    )
    .expect("маркер записан");
    git_out(&carrier, &["add", "carrier-marker.txt"]);
    git_out(&carrier, &["commit", "-q", "-m", "carrier marker"]);
    git_out(&carrier, &["push", "-q", "origin", "master"]);
    git_out(&carrier, &["fetch", "-q", "origin"]);
    Fixture { root, carrier }
}

fn run_task_env(env_root: &Path, cwd: &Path, row: &str) -> std::process::Output {
    let (bash, mut cmd) = bash_cmd();
    cmd.arg(script_path())
        .arg(row)
        .env("UWUWU_ENV_ROOT", env_root)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| panic!("bash вызывается: {bash}: {e}"))
}

/// #2841: прогон заданной копии скрипта — BASH_SOURCE копии задаёт каталог
/// «хаба», рядом с которым ищется установщик драйвера снимка.
fn run_task_env_at(script: &Path, env_root: &Path, cwd: &Path, row: &str) -> std::process::Output {
    let (bash, mut cmd) = bash_cmd();
    cmd.arg(script)
        .arg(row)
        .env("UWUWU_ENV_ROOT", env_root)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| panic!("bash вызывается: {bash}: {e}"))
}

/// Копия task-env.sh в каталог «хаба» фикстуры; установщик (и его драйвер,
/// если рядом есть) копируется при Some (#2841).
fn hub_copy(hub_dir: &Path, installer: Option<&Path>) -> PathBuf {
    std::fs::create_dir_all(hub_dir).expect("каталог хаба создан");
    copy_script(&script_path(), &hub_dir.join("task-env.sh"));
    if let Some(src) = installer {
        copy_script(src, &hub_dir.join("install-size-limits-driver.sh"));
        let driver_src = src
            .parent()
            .expect("родитель установщика")
            .join("size-limits-merge-driver.sh");
        if driver_src.is_file() {
            copy_script(&driver_src, &hub_dir.join("size-limits-merge-driver.sh"));
        }
    }
    hub_dir.join("task-env.sh")
}

/// Значение git-config без паники на отсутствующем ключе (в отличие от
/// git_out, который требует успеха команды).
fn git_config_get(dir: &Path, key: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("config")
        .arg("--get")
        .arg(key)
        .output()
        .expect("git config вызывается");
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        None
    }
}

fn cleanup(fx: Fixture) {
    let _ = std::fs::remove_dir_all(&fx.root);
}

#[test]
fn task_env_creates_worktree_carrying_carrier_code() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let out = run_task_env(&env_root, &fx.carrier, "1333fx");
    assert!(
        out.status.success(),
        "скрипт зелёный: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let env_dir = env_root.join("1333fx");
    let repo = env_dir.join("repo");
    assert!(
        repo.join(".git").exists(),
        "env repo создан: {}",
        repo.display()
    );
    let (head, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    let (base, _) = git_out(&fx.carrier, &["rev-parse", "origin/master"]);
    assert_eq!(
        head.trim(),
        base.trim(),
        "env-ворктри от origin-базы носителя"
    );
    let (branch, _) = git_out(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert_eq!(branch.trim(), "work/task-1333fx", "ветка work/task-<row>");
    assert!(
        repo.join("carrier-marker.txt").exists(),
        "env несёт код носителя (маркер читается в ворктри)"
    );
    assert!(
        env_dir.join("scratch").is_dir() && env_dir.join("logs").is_dir(),
        "схема канона: repo/scratch/logs"
    );
    cleanup(fx);
}

#[test]
fn task_env_reuses_existing_worktree_without_touching_working_state() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let first = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stderr_first = String::from_utf8_lossy(&first.stderr);
    assert!(
        first.status.success(),
        "первый вызов создал env: stderr={stderr_first}"
    );
    let repo = env_root.join("1504fx").join("repo");
    std::fs::write(repo.join("local-edit.txt"), "working state\n").expect("правка записана");
    let (head_before, _) = git_out(&repo, &["rev-parse", "HEAD"]);

    let second = run_task_env(&env_root, &fx.carrier, "1504fx");

    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(
        second.status.success(),
        "повторный вызов по живому env зелёный: stderr={stderr}"
    );
    assert!(!stderr.contains("fatal"), "fatal в stderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(repo.join("local-edit.txt")).expect("правка читается"),
        "working state\n",
        "рабочее состояние ворктри не тронуто"
    );
    let (head_after, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head_after, head_before, "HEAD ворктри не сдвинулся");
    cleanup(fx);
}

#[test]
fn task_env_reuses_classic_checkout_with_git_directory() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let repo = env_root.join("1504fx").join("repo");
    std::fs::create_dir_all(repo.parent().expect("env-каталог")).expect("env-каталог создан");
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            repo.to_str().expect("utf8"),
        ],
    );
    let (head_before, _) = git_out(&repo, &["rev-parse", "HEAD"]);

    let out = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        out.status.success(),
        "классический чекаут с .git-каталогом переиспользуется: stderr={stderr}"
    );
    let (head_after, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head_after, head_before, "HEAD чекаута не сдвинулся");
    cleanup(fx);
}

#[test]
fn task_env_does_not_report_ready_over_stray_git_marker() {
    if skip_if_no_bash() {
        return;
    }
    // Гард re-use требует не только наличия .git, но и настоящего git-носителя:
    // указатель на несуществующий gitdir не должен молча считаться живым env.
    // Оракул — код возврата, а не формулировка stdout.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let repo = env_root.join("1504fx").join("repo");
    std::fs::create_dir_all(&repo).expect("repo-каталог создан");
    let gone = fx.root.join("gone-gitdir");
    std::fs::write(repo.join(".git"), format!("gitdir: {}\n", gone.display()))
        .expect("stray .git записан");

    let out = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        !out.status.success(),
        "сломанный .git не считается живым env: stdout={stdout} stderr={stderr}"
    );
    cleanup(fx);
}

#[test]
fn task_env_creates_worktree_for_empty_dir_inside_foreign_git_tree() {
    if skip_if_no_bash() {
        return;
    }
    // Первая половина гарда: пустой repo без .git внутри чужого git-дерева —
    // не env. Без проверки [ -e "$repo/.git" ] git нашёл бы родителя и
    // ушёл в re-use, не создав ворктри.
    let fx = fixture();
    let env_root = fx.carrier.join("env-inside");
    let repo = env_root.join("1504fx").join("repo");
    std::fs::create_dir_all(&repo).expect("пустой repo-каталог создан");

    let out = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        repo.join(".git").exists(),
        "пустой каталог внутри чужого git-дерева не считается env: stdout={stdout} stderr={stderr}"
    );
    let (branch, _) = git_out(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert_eq!(
        branch.trim(),
        "work/task-1504fx",
        "создан ворктри с веткой задачи"
    );
    assert!(
        repo.join("carrier-marker.txt").exists(),
        "ворктри несёт код носителя"
    );
    cleanup(fx);
}

#[test]
fn task_env_reuse_refreshes_remote_refs_without_moving_head() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let first = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stderr_first = String::from_utf8_lossy(&first.stderr);
    assert!(
        first.status.success(),
        "первый вызов создал env: stderr={stderr_first}"
    );
    let repo = env_root.join("1504fx").join("repo");
    let (base_before, _) = git_out(&repo, &["rev-parse", "origin/master"]);

    // Отдельный клон двигает origin: в ворктри env реф остаётся старым.
    let pusher = fx.root.join("pusher");
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            pusher.to_str().expect("utf8"),
        ],
    );
    std::fs::write(pusher.join("remote-marker.txt"), "origin moved\n").expect("маркер записан");
    git_out(&pusher, &["add", "remote-marker.txt"]);
    git_out(&pusher, &["commit", "-q", "-m", "origin moved"]);
    git_out(&pusher, &["push", "-q", "origin", "master"]);
    git_out(&pusher, &["fetch", "-q", "origin"]);
    let (base_after, _) = git_out(&pusher, &["rev-parse", "origin/master"]);
    assert_ne!(
        base_before.trim(),
        base_after.trim(),
        "arrange: origin сдвинулся"
    );
    let (stale_origin, _) = git_out(&repo, &["rev-parse", "origin/master"]);
    assert_eq!(
        stale_origin.trim(),
        base_before.trim(),
        "arrange: реф env ещё старый"
    );

    let second = run_task_env(&env_root, &fx.carrier, "1504fx");
    let stderr = String::from_utf8_lossy(&second.stderr);

    assert!(
        second.status.success(),
        "повторный вызов зелёный: stderr={stderr}"
    );
    let (env_origin, _) = git_out(&repo, &["rev-parse", "origin/master"]);
    assert_eq!(
        env_origin.trim(),
        base_after.trim(),
        "reuse подтянул рефсы origin"
    );
    let (head, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head.trim(), base_before.trim(), "HEAD ворктри не сдвинулся");
    cleanup(fx);
}

/// Отдельный клон двигает origin/master коммитом с файлом `name`.
fn advance_origin(fx: &Fixture, tag: &str, name: &str, content: &str) -> String {
    let pusher = fx.root.join(format!("pusher-{tag}"));
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            pusher.to_str().expect("utf8"),
        ],
    );
    std::fs::write(pusher.join(name), content).expect("файл пушера записан");
    git_out(&pusher, &["add", name]);
    git_out(
        &pusher,
        &["commit", "-q", "-m", &format!("origin advance {tag}")],
    );
    git_out(&pusher, &["push", "-q", "origin", "master"]);
    let (head, _) = git_out(&pusher, &["rev-parse", "HEAD"]);
    head.trim().to_string()
}

#[test]
fn task_env_refresh_ff_advances_clean_master() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let new_head = advance_origin(&fx, "ff", "fresh-marker.txt", "origin fresh\n");

    let out = run_task_env(&env_root, &fx.carrier, "2321ff");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "скрипт зелёный: {stdout}");
    assert!(
        stdout.contains("master refresh: обновлён"),
        "исход одной строкой: {stdout}"
    );
    let (carrier_head, _) = git_out(&fx.carrier, &["rev-parse", "HEAD"]);
    assert_eq!(carrier_head.trim(), new_head, "мастер продвинут ff");
    assert!(
        fx.carrier.join("fresh-marker.txt").exists(),
        "свежий файл носителя в мастере после refresh"
    );
    assert!(
        env_root.join("2321ff/repo/fresh-marker.txt").exists(),
        "env создан от свежего origin"
    );

    // Повторный запуск (ветка переиспользования) идемпотентен.
    let repo = env_root.join("2321ff/repo");
    let (env_head_before, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    let second = run_task_env(&env_root, &fx.carrier, "2321ff");
    let stdout2 = String::from_utf8_lossy(&second.stdout);
    assert!(
        second.status.success(),
        "повторный запуск зелёный: {stdout2}"
    );
    assert!(
        stdout2.contains("master refresh: актуален"),
        "идемпотентный исход: {stdout2}"
    );
    let (env_head_after, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(env_head_after, env_head_before, "HEAD env не сдвинулся");
    cleanup(fx);
}

#[test]
fn task_env_refresh_skips_dirty_master_and_spawn_survives() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    advance_origin(&fx, "dirty", "fresh-marker.txt", "origin fresh\n");
    std::fs::write(fx.carrier.join("carrier-marker.txt"), "dirty edit\n")
        .expect("грязная правка записана");

    let out = run_task_env(&env_root, &fx.carrier, "2321dirty");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "спавн не падает на грязном мастере: {stdout}"
    );
    assert!(
        stdout.contains("master refresh: пропущен (грязно)"),
        "причина пропуска названа: {stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.carrier.join("carrier-marker.txt")).expect("правка читается"),
        "dirty edit\n",
        "грязное рабочее состояние мастера не тронуто"
    );
    assert!(
        env_root.join("2321dirty/repo").join(".git").exists(),
        "env поднялся несмотря на пропуск"
    );
    cleanup(fx);
}

#[test]
fn task_env_refresh_skips_diverged_master() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    advance_origin(&fx, "div", "fresh-marker.txt", "origin fresh\n");
    std::fs::write(fx.carrier.join("local-only.txt"), "local\n").expect("локальный файл записан");
    git_out(&fx.carrier, &["add", "local-only.txt"]);
    git_out(&fx.carrier, &["commit", "-q", "-m", "local commit"]);
    let (local_head, _) = git_out(&fx.carrier, &["rev-parse", "HEAD"]);

    let out = run_task_env(&env_root, &fx.carrier, "2321div");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "спавн жив при дивергенции: {stdout}");
    assert!(
        stdout.contains("master refresh: пропущен (дивергенция)"),
        "причина названа: {stdout}"
    );
    let (head_after, _) = git_out(&fx.carrier, &["rev-parse", "HEAD"]);
    assert_eq!(head_after, local_head, "локальный HEAD мастера не тронут");
    cleanup(fx);
}

#[test]
fn task_env_refresh_reports_untracked_file_blocking_ff() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    advance_origin(&fx, "untracked", "blocked.txt", "upstream\n");
    std::fs::write(fx.carrier.join("blocked.txt"), "local untracked\n")
        .expect("неотслеживаемый файл записан");
    let (head_before, _) = git_out(&fx.carrier, &["rev-parse", "HEAD"]);

    let out = run_task_env(&env_root, &fx.carrier, "2321untr");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "спавн жив при запрете ff: {stdout}");
    assert!(
        stdout.contains("master refresh: пропущен (ff запрещён неотслеживаемым файлом)"),
        "причина названа закрытым списком: {stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.carrier.join("blocked.txt")).expect("файл читается"),
        "local untracked\n",
        "неотслеживаемый файл не перезаписан"
    );
    let (head_after, _) = git_out(&fx.carrier, &["rev-parse", "HEAD"]);
    assert_eq!(head_after, head_before, "HEAD мастера не сдвинулся");
    cleanup(fx);
}

#[test]
fn task_env_refresh_skips_classic_checkout() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let env_root = fx.root.join("env");
    let repo = env_root.join("2321classic/repo");
    std::fs::create_dir_all(repo.parent().expect("env-каталог")).expect("env-каталог создан");
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            repo.to_str().expect("utf8"),
        ],
    );
    let (head_before, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    advance_origin(&fx, "classic", "fresh-marker.txt", "origin fresh\n");

    let out = run_task_env(&env_root, &fx.carrier, "2321classic");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "классический чекаут переиспользуется: {stdout}"
    );
    assert!(
        stdout.contains("master refresh: пропущен (classic checkout)"),
        "причина названа: {stdout}"
    );
    let (head_after, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(
        head_after, head_before,
        "HEAD классического чекаута не продвинут refresh-ем"
    );
    cleanup(fx);
}

fn copy_script(src: &Path, dst: &Path) {
    let text =
        std::fs::read_to_string(src).unwrap_or_else(|e| panic!("{} читается: {e}", src.display()));
    std::fs::write(dst, text).unwrap_or_else(|e| panic!("{} записан: {e}", dst.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o755))
            .expect("исполняемость выставлена");
    }
}

fn run_installer(installer: &Path, target: &Path) -> String {
    let (bash, mut cmd) = bash_cmd();
    let out = cmd
        .arg(installer)
        .arg(target)
        .output()
        .unwrap_or_else(|e| panic!("установщик вызывается: {bash}: {e}"));
    assert!(
        out.status.success(),
        "установщик зелёный: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (cmd, _) = git_out(target, &["config", "merge.size-limits.driver"]);
    cmd.trim().to_owned()
}

#[test]
fn task_env_gates_size_limits_driver_by_merge_attr_2841() {
    if skip_if_no_bash() {
        return;
    }
    // #2841: блок драйвера снимка работает только у проектов с
    // `merge=size-limits` в .gitattributes, а установщик ищется рядом со
    // скриптом (хаб), не в чекауте проекта. Дефолтная фикстура атрибута
    // не несёт: спавн без единой строки драйвера и без конфига — даже
    // при живом установщике рядом с настоящим скриптом.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let ops_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops");
    let real_installer = ops_src.join("install-size-limits-driver.sh");

    let out = run_task_env(&env_root, &fx.carrier, "2841gateoff");
    assert!(
        out.status.success(),
        "task-env без merge=size-limits зелёный: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        !stdout.contains("size-limits merge driver"),
        "гейт выключен — строки драйвера нет вовсе: {stdout}"
    );
    assert!(
        stdout.contains("env ready"),
        "спавн дошёл до конца: {stdout}"
    );
    let repo_off = env_root.join("2841gateoff").join("repo");
    assert_eq!(
        git_config_get(&repo_off, "merge.size-limits.driver"),
        None,
        "конфиг драйвера без merge=size-limits не ставится"
    );

    // Гейт включён: .gitattributes носителя несёт merge=size-limits.
    std::fs::write(
        fx.carrier.join(".gitattributes"),
        "server/crates/server/tests/size_limits_baseline.toml merge=size-limits\n",
    )
    .expect(".gitattributes записан");
    git_out(&fx.carrier, &["add", ".gitattributes"]);
    git_out(&fx.carrier, &["commit", "-q", "-m", "carrier merge attr"]);
    git_out(&fx.carrier, &["push", "-q", "origin", "master"]);
    git_out(&fx.carrier, &["fetch", "-q", "origin"]);

    // Установщик из хаба (копия скрипта): драйвер пишется стабильным
    // путём в хабе, не в эфемерном env (#2518), предупреждения нет.
    let hub_script = hub_copy(&fx.root.join("hub-ok"), Some(&real_installer));
    let out = run_task_env_at(&hub_script, &env_root, &fx.carrier, "2841gateon");
    assert!(
        out.status.success(),
        "task-env с гейтом и установщиком зелёный: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        !stdout.contains("size-limits merge driver: предупреждение"),
        "успешная установка без предупреждения: {stdout}"
    );
    assert!(
        stdout.contains("env ready"),
        "спавн дошёл до конца: {stdout}"
    );
    let repo = env_root.join("2841gateon").join("repo");
    let driver_cmd = git_config_get(&repo, "merge.size-limits.driver")
        .expect("конфиг драйвера поставлен при merge=size-limits");
    let hub_driver = std::fs::canonicalize(
        hub_script
            .parent()
            .expect("каталог хаба")
            .join("size-limits-merge-driver.sh"),
    )
    .expect("драйвер хаба канонизирован");
    assert!(
        driver_cmd.contains(hub_driver.to_str().expect("utf8"))
            && driver_cmd.contains("%O %A %B %L %P"),
        "путь драйвера — у установщика хаба: {driver_cmd}"
    );
    assert!(
        !driver_cmd.contains(env_root.to_str().expect("utf8")),
        "путь драйвера не внутри эфемерного env: {driver_cmd}"
    );
    let first_token = match driver_cmd.strip_prefix('"') {
        Some(rest) => rest.split('"').next().expect("закавыченный путь"),
        None => driver_cmd.split_whitespace().next().expect("первый токен"),
    };
    let driver_path = Path::new(first_token);
    std::fs::remove_dir_all(&env_root).expect("env-ворктри снесён");
    assert!(
        driver_path.is_file(),
        "путь из конфига указывает на файл после сноса env: {}",
        driver_path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            std::fs::metadata(driver_path)
                .expect("метаданные драйвера")
                .permissions()
                .mode()
                & 0o111
                != 0,
            "файл драйвера исполняемый: {}",
            driver_path.display()
        );
    }

    // Гейт включён, установщик падает: громкое предупреждение, спавн цел.
    let failing_src = fx.root.join("failing-installer.sh");
    std::fs::write(&failing_src, "#!/usr/bin/env bash\nexit 1\n")
        .expect("падающий установщик записан");
    let hub_fail = hub_copy(&fx.root.join("hub-fail"), Some(&failing_src));
    let out = run_task_env_at(&hub_fail, &env_root, &fx.carrier, "2841failing");
    assert!(
        out.status.success(),
        "task-env с падающим установщиком не падает: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        stdout.contains("size-limits merge driver: предупреждение"),
        "предупреждение о падающем установщике в stdout: {stdout}"
    );
    assert!(
        stdout.contains("env ready"),
        "спавн дошёл до конца: {stdout}"
    );

    // Гейт включён, установщика рядом со скриптом нет: предупреждение
    // называет путь, спавн цел.
    let hub_none = hub_copy(&fx.root.join("hub-empty"), None);
    let out = run_task_env_at(&hub_none, &env_root, &fx.carrier, "2841noinst");
    assert!(
        out.status.success(),
        "task-env без установщика не падает: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        stdout.contains("size-limits merge driver: предупреждение")
            && stdout.contains("установщик не найден"),
        "предупреждение об отсутствии установщика в stdout: {stdout}"
    );
    assert!(
        stdout.contains("env ready"),
        "спавн дошёл до конца: {stdout}"
    );

    // Цель без драйвера: путь берётся из места самого установщика,
    // конфиг ставится в целевой репозиторий.
    let plain = fx.root.join("plain");
    std::fs::create_dir_all(&plain).expect("целевой каталог создан");
    git_out(&plain, &["init", "-q", "-b", "master", "."]);
    let fallback_cmd = run_installer(&real_installer, &plain);
    assert!(
        fallback_cmd.contains(
            std::fs::canonicalize(ops_src.join("size-limits-merge-driver.sh"))
                .expect("канонический путь драйвера")
                .to_str()
                .expect("utf8")
        ),
        "путь — собственный драйвер установщика целиком, конфиг в целевой репозиторий: {fallback_cmd}"
    );

    // Идемпотентность: тот же установщик хаба на другой целевой
    // репозиторий даёт ту же строку команды, что спавн выше.
    let plain2 = fx.root.join("plain2");
    std::fs::create_dir_all(&plain2).expect("целевой каталог создан");
    git_out(&plain2, &["init", "-q", "-b", "master", "."]);
    let hub_installer = hub_script
        .parent()
        .expect("каталог хаба")
        .join("install-size-limits-driver.sh");
    let again_cmd = run_installer(&hub_installer, &plain2);
    assert_eq!(again_cmd, driver_cmd, "повторная установка — тот же путь");
    cleanup(fx);
}

#[test]
fn size_limits_installer_quotes_stable_path_with_space_to_existing_executable() {
    if skip_if_no_bash() {
        return;
    }
    // uwuwu#2465/#2518, вынесено из спавн-теста по Low ревью тестов:
    // квотинг пинится на стабильном пути с пробелом (не на пути env), а
    // закавыченный путь обязан существовать и быть исполняемым.
    let fx = fixture();
    let ops_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops");

    // Arrange: установщик и драйвер в каталоге с пробелом.
    let stable = fx.root.join("stable with space");
    std::fs::create_dir_all(&stable).expect("стабильный каталог создан");
    for name in [
        "install-size-limits-driver.sh",
        "size-limits-merge-driver.sh",
    ] {
        copy_script(&ops_src.join(name), &stable.join(name));
    }
    let plain = fx.root.join("plain");
    std::fs::create_dir_all(&plain).expect("целевой каталог создан");
    git_out(&plain, &["init", "-q", "-b", "master", "."]);

    // Act
    let quoted_cmd = run_installer(&stable.join("install-size-limits-driver.sh"), &plain);

    // Assert: путь закавычен, и закавыченное — существующий исполняемый драйвер.
    assert!(
        quoted_cmd.starts_with('"') && quoted_cmd.contains("stable with space"),
        "путь с пробелом в конфиге закавычен: {quoted_cmd}"
    );
    let quoted_path = quoted_cmd
        .trim_start_matches('"')
        .split('"')
        .next()
        .expect("закавыченный путь");
    let driver_path = Path::new(quoted_path);
    assert!(
        driver_path.is_file(),
        "закавыченный путь указывает на файл: {}",
        driver_path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            std::fs::metadata(driver_path)
                .expect("метаданные драйвера")
                .permissions()
                .mode()
                & 0o111
                != 0,
            "закавыченный драйвер исполняемый: {}",
            driver_path.display()
        );
    }
    cleanup(fx);
}

#[test]
fn size_limits_installer_without_own_driver_takes_target_driver() {
    if skip_if_no_bash() {
        return;
    }
    // uwuwu#2518, вынесено из спавн-теста по Low ревью тестов:
    // установщик без драйвера рядом берёт драйвер целевого дерева.
    let fx = fixture();
    let ops_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops");

    // Arrange: lonely установщик без собственного драйвера; цель с драйвером.
    let lonely = fx.root.join("lonely");
    std::fs::create_dir_all(&lonely).expect("каталог установщика создан");
    copy_script(
        &ops_src.join("install-size-limits-driver.sh"),
        &lonely.join("install-size-limits-driver.sh"),
    );
    let target = fx.root.join("target");
    let target_ops = target.join("server/ops");
    std::fs::create_dir_all(&target_ops).expect("каталог драйвера цели создан");
    git_out(&target, &["init", "-q", "-b", "master", "."]);
    copy_script(
        &ops_src.join("size-limits-merge-driver.sh"),
        &target_ops.join("size-limits-merge-driver.sh"),
    );

    // Act
    let lonely_cmd = run_installer(&lonely.join("install-size-limits-driver.sh"), &target);

    // Assert
    assert!(
        lonely_cmd.contains(
            target_ops
                .join("size-limits-merge-driver.sh")
                .to_str()
                .expect("utf8")
        ),
        "fallback — драйвер целевого дерева: {lonely_cmd}"
    );
    cleanup(fx);
}

#[test]
fn size_limits_installer_falls_back_to_target_driver_when_own_driver_not_executable() {
    if skip_if_no_bash() {
        return;
    }
    // uwuwu#2518 пин приоритета: собственный драйвер первичен лишь будучи
    // исполняемым; файл без бита +x обязан уступить драйверу целевого дерева
    // (мутация -x в -e здесь краснеет).
    let fx = fixture();
    let ops_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops");

    // Arrange: установщик в lonely с НЕисполняемым собственным драйвером.
    let lonely = fx.root.join("lonely");
    std::fs::create_dir_all(&lonely).expect("каталог установщика создан");
    copy_script(
        &ops_src.join("install-size-limits-driver.sh"),
        &lonely.join("install-size-limits-driver.sh"),
    );
    copy_script(
        &ops_src.join("size-limits-merge-driver.sh"),
        &lonely.join("size-limits-merge-driver.sh"),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            lonely.join("size-limits-merge-driver.sh"),
            std::fs::Permissions::from_mode(0o644),
        )
        .expect("бит исполняемости снят у собственного драйвера");
    }

    // Arrange: целевой репозиторий с исполняемым драйвером.
    let target = fx.root.join("target");
    let target_ops = target.join("server/ops");
    std::fs::create_dir_all(&target_ops).expect("каталог драйвера цели создан");
    git_out(&target, &["init", "-q", "-b", "master", "."]);
    copy_script(
        &ops_src.join("size-limits-merge-driver.sh"),
        &target_ops.join("size-limits-merge-driver.sh"),
    );

    // Act
    let cmd = run_installer(&lonely.join("install-size-limits-driver.sh"), &target);

    // Assert: выбран драйвер целевого дерева, не собственный неисполняемый.
    assert!(
        cmd.contains(
            target_ops
                .join("size-limits-merge-driver.sh")
                .to_str()
                .expect("utf8")
        ) && !cmd.contains(lonely.to_str().expect("utf8")),
        "fallback при неисполняемом собственном драйвере: {cmd}"
    );
    cleanup(fx);
}

#[test]
fn size_limits_installer_fails_loudly_naming_both_paths_when_no_driver_executable() {
    if skip_if_no_bash() {
        return;
    }
    // uwuwu#2518 пин отказа: нет ни собственного, ни целевого исполняемого
    // драйвера — громкий отказ с обоими проверенными путями и без записи
    // конфига (мутация тихого fallback/пропуска здесь краснеет).
    let fx = fixture();
    let ops_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops");

    // Arrange: lonely установщик без драйвера рядом; пустая цель без драйвера.
    let lonely = fx.root.join("lonely");
    std::fs::create_dir_all(&lonely).expect("каталог установщика создан");
    copy_script(
        &ops_src.join("install-size-limits-driver.sh"),
        &lonely.join("install-size-limits-driver.sh"),
    );
    let empty = fx.root.join("empty");
    std::fs::create_dir_all(&empty).expect("целевой каталог создан");
    git_out(&empty, &["init", "-q", "-b", "master", "."]);

    // Act
    let (bash, mut cmd) = bash_cmd();
    let out = cmd
        .arg(lonely.join("install-size-limits-driver.sh"))
        .arg(&empty)
        .output()
        .unwrap_or_else(|e| panic!("установщик вызывается: {bash}: {e}"));

    // Assert: отказ, оба пути в stderr, конфиг не записан.
    assert!(!out.status.success(), "отказ без исполняемого драйвера");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let own = lonely.join("size-limits-merge-driver.sh");
    let tgt = empty.join("server/ops/size-limits-merge-driver.sh");
    assert!(
        stderr.contains(own.to_str().expect("utf8"))
            && stderr.contains(tgt.to_str().expect("utf8")),
        "отказ называет оба проверенных пути: {stderr}"
    );
    let cfg = Command::new("git")
        .args(["-C", empty.to_str().expect("utf8")])
        .args(["config", "--get", "merge.size-limits.driver"])
        .output()
        .expect("git config вызывается");
    assert!(
        !cfg.status.success(),
        "конфиг драйвера не записан при отказе"
    );
    cleanup(fx);
}

/// Второй независимый репозиторий (bare-origin + клон) рядом с фикстурой:
/// «чужой» проект для гарда reuse (#2636).
fn second_repo(root: &Path, name: &str) -> (PathBuf, PathBuf) {
    let bare = root.join(format!("{name}.git"));
    git_out(
        root,
        &[
            "init",
            "--bare",
            "-b",
            "master",
            bare.to_str().expect("utf8"),
        ],
    );
    let clone = root.join(name);
    git_out(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            clone.to_str().expect("utf8"),
        ],
    );
    std::fs::write(clone.join("foreign-marker.txt"), "foreign repo\n").expect("маркер записан");
    git_out(&clone, &["add", "foreign-marker.txt"]);
    git_out(&clone, &["commit", "-q", "-m", "foreign marker"]);
    git_out(&clone, &["push", "-q", "origin", "master"]);
    git_out(&clone, &["fetch", "-q", "origin"]);
    (bare, clone)
}

#[test]
fn task_env_reuse_from_foreign_repo_refuses_without_touching_env() {
    if skip_if_no_bash() {
        return;
    }
    // UC-2 (#2636): env поднят из A, повтор из чужого B — громкий отказ,
    // обе стороны в stderr, env не тронут (HEAD, origin-реф, локальная правка).
    let fx = fixture();
    let env_root = fx.root.join("env");
    let first = run_task_env(&env_root, &fx.carrier, "2636fx");
    let stderr_first = String::from_utf8_lossy(&first.stderr);
    assert!(
        first.status.success(),
        "первый вызов создал env: {stderr_first}"
    );
    let repo = env_root.join("2636fx").join("repo");
    std::fs::write(repo.join("local-edit.txt"), "working state\n").expect("правка записана");
    // Двигаем origin A отдельным клоном: если бы отказный вызов успел
    // сделать fetch, origin-реф env пополз бы — страж Low 2 ревью плана.
    let pusher = fx.root.join("pusher");
    let bare_a = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare_a.to_str().expect("utf8"),
            pusher.to_str().expect("utf8"),
        ],
    );
    std::fs::write(pusher.join("pusher-marker.txt"), "pushed after env\n").expect("маркер");
    git_out(&pusher, &["add", "pusher-marker.txt"]);
    git_out(&pusher, &["commit", "-q", "-m", "pusher marker"]);
    git_out(&pusher, &["push", "-q", "origin", "master"]);
    let (head_before, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    let (origin_ref_before, _) = git_out(&repo, &["rev-parse", "origin/master"]);

    let (bare_b, foreign) = second_repo(&fx.root, "foreign");
    let out = run_task_env(&env_root, &foreign, "2636fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "reuse из чужого репозитория отказывает: stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stdout.contains("env ready"),
        "отказ не рапортует готовность: {stdout}"
    );
    // uwuwu#2655 срез 4: путь отказа reuse завершается до блока установщика
    // драйвера — предупреждения о драйвере нет по построению.
    assert!(
        !stdout.contains("size-limits merge driver: предупреждение"),
        "отказ reuse без предупреждения драйвера: {stdout}"
    );
    for needle in [
        bare_a.to_str().expect("utf8"),
        bare_b.to_str().expect("utf8"),
        fx.carrier.to_str().expect("utf8"),
        foreign.to_str().expect("utf8"),
    ] {
        assert!(
            stderr.contains(needle),
            "stderr называет {needle}: {stderr}"
        );
    }
    let (head_after, _) = git_out(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head_after, head_before, "HEAD env не сдвинулся при отказе");
    let (origin_ref_after, _) = git_out(&repo, &["rev-parse", "origin/master"]);
    assert_eq!(
        origin_ref_after, origin_ref_before,
        "origin-реф env не тронут: fetch до гарда не дошёл"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("local-edit.txt")).expect("правка читается"),
        "working state\n",
        "локальная правка env цела при отказе"
    );
    cleanup(fx);
}

#[test]
fn task_env_final_line_names_source_on_create_and_reuse() {
    if skip_if_no_bash() {
        return;
    }
    // UC-1 (#2636): финальная строка называет путь чекаута-источника и origin —
    // и при создании, и при reuse.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let bare = fx.root.join("origin.git");
    for (label, out) in [
        ("создание", run_task_env(&env_root, &fx.carrier, "2636fx")),
        ("reuse", run_task_env(&env_root, &fx.carrier, "2636fx")),
    ] {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{label}: скрипт зелёный: {stderr}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(fx.carrier.to_str().expect("utf8")),
            "{label}: stdout называет путь чекаута-источника: {stdout}"
        );
        assert!(
            stdout.contains(bare.to_str().expect("utf8")),
            "{label}: stdout называет origin источника: {stdout}"
        );
    }
    cleanup(fx);
}

#[test]
fn task_env_reuse_from_non_git_cwd_refuses_naming_env_source() {
    if skip_if_no_bash() {
        return;
    }
    // Случай 5 таблицы (#2636): reuse из cwd вне git — отказ, env-источник назван.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let first = run_task_env(&env_root, &fx.carrier, "2636fx");
    let stderr_first = String::from_utf8_lossy(&first.stderr);
    assert!(
        first.status.success(),
        "первый вызов создал env: {stderr_first}"
    );

    let out = run_task_env(&env_root, &fx.root, "2636fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "reuse из не-git cwd отказывает: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains(fx.carrier.to_str().expect("utf8")),
        "stderr называет env-источник: {stderr}"
    );
    // Подсказка именно не-git ветки (Low ревью результата): общий гард
    // говорит «разные репозитории» — без этого ассерта отключение спец-ветки
    // случая 5 пин не роняет.
    assert!(
        stderr.contains("cwd не внутри git-чекаута проекта"),
        "stderr называет причину не-git ветки: {stderr}"
    );
    cleanup(fx);
}

#[test]
fn task_env_reuse_refuses_when_both_repos_have_no_origin() {
    if skip_if_no_bash() {
        return;
    }
    // Случай 6 таблицы (#2636, Low 2 ревью плана): оба репозитория без origin,
    // клоны разные — доказать «тот же» нечем, отказ в безопасную сторону.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let repo = env_root.join("2636fx").join("repo");
    std::fs::create_dir_all(repo.parent().expect("env-каталог")).expect("env-каталог создан");
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            repo.to_str().expect("utf8"),
        ],
    );
    git_out(&repo, &["remote", "remove", "origin"]);
    let (_, foreign) = second_repo(&fx.root, "foreign");
    git_out(&foreign, &["remote", "remove", "origin"]);

    let out = run_task_env(&env_root, &foreign, "2636fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "два без-origin клона — отказ, не «равны пустые origin»: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains(foreign.to_str().expect("utf8")),
        "stderr называет cwd-сторону: {stderr}"
    );
    cleanup(fx);
}

#[test]
fn task_env_userinfo_origin_masked_and_token_difference_passes() {
    if skip_if_no_bash() {
        return;
    }
    // Случай 10 таблицы (#2636, Low 2): разные токены одного хоста/пути —
    // проход reuse без ложного отказа; userinfo в stdout не появляется.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let repo = env_root.join("2636fx").join("repo");
    std::fs::create_dir_all(repo.parent().expect("env-каталог")).expect("env-каталог создан");
    let bare = fx.root.join("origin.git");
    git_out(
        &fx.root,
        &[
            "clone",
            "-q",
            bare.to_str().expect("utf8"),
            repo.to_str().expect("utf8"),
        ],
    );
    git_out(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            "https://token-one@127.0.0.1/owner/repo.git",
        ],
    );
    git_out(
        &fx.carrier,
        &[
            "remote",
            "set-url",
            "origin",
            "https://token-two@127.0.0.1/owner/repo.git",
        ],
    );

    let out = run_task_env(&env_root, &fx.carrier, "2636fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "разные токены одного пути — reuse проходит: stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stdout.contains("token-one") && !stdout.contains("token-two"),
        "userinfo не печатается в stdout: {stdout}"
    );
    assert!(
        stdout.contains("***@127.0.0.1"),
        "origin в stdout маскирован: {stdout}"
    );
    cleanup(fx);
}

#[test]
fn task_env_reuse_from_env_worktree_itself_passes_without_origin() {
    if skip_if_no_bash() {
        return;
    }
    // Случай 2 таблицы идентичности (#2636, пин тестера): cwd — сам env-ворктри
    // этой строки. Origin снят (конфиг общий на мастер и ворктри), поэтому
    // пройти reuse может только по общему родителю git-common-dir.
    let fx = fixture();
    let env_root = fx.root.join("env");
    let first = run_task_env(&env_root, &fx.carrier, "2636fx");
    let stderr_first = String::from_utf8_lossy(&first.stderr);
    assert!(
        first.status.success(),
        "первый вызов создал env: {stderr_first}"
    );
    let repo = env_root.join("2636fx").join("repo");
    git_out(&repo, &["remote", "remove", "origin"]);

    let out = run_task_env(&env_root, &repo, "2636fx");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "reuse из самого env-ворктри проходит по common-dir без origin: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains(fx.carrier.to_str().expect("utf8")),
        "финальная строка называет мастер-источник: {stdout}"
    );
    assert!(
        stdout.contains("origin none"),
        "снятый origin честно назван none: {stdout}"
    );
    cleanup(fx);
}

#[test]
fn task_env_rejects_empty_row_loudly() {
    if skip_if_no_bash() {
        return;
    }
    let fx = fixture();
    let out = run_task_env(&fx.root.join("env"), &fx.carrier, "");
    assert!(
        !out.status.success(),
        "пустой row-id — громкий отказ, не тихое создание"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("usage: task-env"),
        "usage-подсказка в stderr: {stderr}"
    );
    cleanup(fx);
}

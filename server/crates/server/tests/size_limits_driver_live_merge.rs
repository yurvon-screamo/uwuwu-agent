// uwuwu#2655 (tester): живой git merge с установленным merge-driver —
// слой поверх прямых вызовов драйвера (%O/%A/%B) в size_limits.rs.
// Отдельный файл: добавление функции в size_limits.rs перешагивает
// qlty-порог file-complexity этого файла (count 51 против порога 50).
use std::path::PathBuf;

fn git_ok(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git вызывается");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn driver_live_git_merge_sums_same_key_deltas() {
    // Нет bash или git — скип с причиной (как driver-тесты size_limits).
    let has_bash = std::process::Command::new("bash")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let has_git = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_bash || !has_git {
        eprintln!("SKIP driver-live-merge (#2655): bash={has_bash} git={has_git}");
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("часы идут")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "uwuwu-size-driver-live-{}-{nanos}",
        std::process::id()
    ));
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ops/size-limits-merge-driver.sh");
    std::fs::create_dir_all(&dir).expect("tmp-каталог живого мержа");
    let snap = |shared: u32| format!("[files]\n\"shared.rs\" = {shared}\n\"a.rs\" = 7\n");
    git_ok(&dir, &["init", "-q", "-b", "master", "."]);
    git_ok(&dir, &["config", "user.email", "t@t"]);
    git_ok(&dir, &["config", "user.name", "t"]);
    git_ok(
        &dir,
        &[
            "config",
            "merge.size-limits.driver",
            &format!("{} %O %A %B %L %P", script.display()),
        ],
    );
    std::fs::write(dir.join(".gitattributes"), "snap.toml merge=size-limits\n")
        .expect("gitattributes");
    let write_all = |shared_lines: &str, shared: u32| {
        std::fs::write(dir.join("shared.rs"), shared_lines).expect("shared записан");
        std::fs::write(dir.join("a.rs"), "a\n".repeat(7)).expect("a записан");
        std::fs::write(dir.join("snap.toml"), snap(shared)).expect("снимок записан");
    };
    // База 10 строк; ветка растит конец (+3), master — начало (+4):
    // правки исходника непересекающиеся, факт слитого файла — 17.
    let base: String = (1..=10).map(|i| format!("l{i}\n")).collect();
    write_all(&base, 10);
    git_ok(&dir, &["add", "-A"]);
    git_ok(&dir, &["commit", "-qm", "base"]);
    git_ok(&dir, &["checkout", "-q", "-b", "feature"]);
    write_all(&format!("{base}f1\nf2\nf3\n"), 13);
    git_ok(&dir, &["add", "-A"]);
    git_ok(&dir, &["commit", "-qm", "ours"]);
    git_ok(&dir, &["checkout", "-q", "master"]);
    let theirs_src: String = (1..=4).map(|i| format!("m{i}\n")).collect();
    write_all(&format!("{theirs_src}{base}"), 14);
    git_ok(&dir, &["add", "-A"]);
    git_ok(&dir, &["commit", "-qm", "theirs"]);
    git_ok(&dir, &["checkout", "-q", "feature"]);
    let merge_out = std::process::Command::new("git")
        .args(["merge", "-q", "master"])
        .current_dir(&dir)
        .output()
        .expect("git merge вызывается");
    assert!(
        merge_out.status.success(),
        "живой мерж чист: {}",
        String::from_utf8_lossy(&merge_out.stderr)
    );
    let merged_snap =
        std::fs::read_to_string(dir.join("snap.toml")).expect("слитый снимок читается");
    // Пороги разведены: сумма дельт 10+3+4=17, ours=13, theirs=14.
    assert!(
        merged_snap.contains("\"shared.rs\" = 17"),
        "сумма дельт в слитом снимке: {merged_snap}"
    );
    assert!(
        !merged_snap.contains("<<<<<<<"),
        "маркеров нет: {merged_snap}"
    );
    let fact = std::fs::read_to_string(dir.join("shared.rs"))
        .expect("слитый shared читается")
        .lines()
        .count();
    assert_eq!(fact, 17, "снимок равен факту слитого исходника");
    let _ = std::fs::remove_dir_all(&dir);
}

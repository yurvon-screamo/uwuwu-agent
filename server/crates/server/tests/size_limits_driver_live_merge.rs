// uwuwu#2655 (tester): живой git merge с установленным merge-driver —
// слой поверх прямых вызовов драйвера (%O/%A/%B) в size_limits.rs.
// Отдельный файл: добавление функции в size_limits.rs перешагивает
// qlty-порог file-complexity этого файла (count 51 против порога 50).
use std::path::PathBuf;

fn bash_present() -> bool {
    std::process::Command::new("bash")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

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
    let has_bash = bash_present();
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
    let merge_ok = merge_out.status.success();
    let merged_snap =
        std::fs::read_to_string(dir.join("snap.toml")).expect("слитый снимок читается");
    let fact = std::fs::read_to_string(dir.join("shared.rs"))
        .expect("слитый shared читается")
        .lines()
        .count();
    // Очистка до ассертов: паника ассерта не оставляет каталог в temp.
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        merge_ok,
        "живой мерж чист: {}",
        String::from_utf8_lossy(&merge_out.stderr)
    );
    // Пороги разведены: сумма дельт 10+3+4=17, ours=13, theirs=14.
    // Точное значение строки (с переводом строки): 17 не префиксно для 170.
    assert!(
        merged_snap.contains("\"shared.rs\" = 17\n"),
        "сумма дельт в слитом снимке: {merged_snap}"
    );
    assert!(
        !merged_snap.contains("<<<<<<<"),
        "маркеров нет: {merged_snap}"
    );
    assert_eq!(fact, 17, "снимок равен факту слитого исходника");
}

// uwuwu#2655 (tester, Low тест-ревью): положительная сумма дельт ниже
// канона рендерится как вычислено, а не отбрасывается и не конфликтует.
// Канон: файл 200 строк, функция 100 строк. База: файл 180, функция 90;
// ours 170/80, theirs 190/95 — суммы 180 и 85, обе ниже канона.
#[test]
fn driver_below_canon_positive_delta_sum_is_rendered() {
    if !bash_present() {
        eprintln!("SKIP driver-below-canon (#2655): bash unavailable");
        return;
    }
    let snap = |file: u32, lines: u32| {
        format!(
            "[files]\n\"f.rs\" = {file}\n\n[[functions]]\nfile = \"f.rs\"\nname = \"f\"\nordinal = 0\nlines = {lines}\n"
        )
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("часы идут")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "uwuwu-size-driver-below-canon-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("tmp-каталог пина ниже канона");
    let (po, pa, pb) = (dir.join("o.toml"), dir.join("a.toml"), dir.join("b.toml"));
    std::fs::write(&po, snap(180, 90)).expect("предок записан");
    std::fs::write(&pa, snap(170, 80)).expect("наша версия записана");
    std::fs::write(&pb, snap(190, 95)).expect("их версия записана");
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ops/size-limits-merge-driver.sh");
    let out = std::process::Command::new("bash")
        .arg(&script)
        .arg(&po)
        .arg(&pa)
        .arg(&pb)
        .arg("label")
        .arg("f.rs")
        .output()
        .expect("драйвер вызывается");
    let merged = std::fs::read_to_string(&pa).expect("снятие %A после драйвера");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "сумма ниже канона чиста: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        merged.contains("\"f.rs\" = 180\n"),
        "файл ниже канона отрендерен как вычислено: {merged}"
    );
    assert!(
        merged.contains("lines = 85\n"),
        "функция ниже канона отрендерена как вычислено: {merged}"
    );
}

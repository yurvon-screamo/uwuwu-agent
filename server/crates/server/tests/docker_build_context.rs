//! Пин: каждый литеральный `include_str!`/`include_bytes!` в сканируемых
//! областях обязан резолвиться в путь, который Dockerfile копирует в
//! build-стадию. Ловит класс слепоты «компиляция читает файл вне
//! build-контекста» локально, а не build-логом Railway в проде (uwuwu#2675).
//! Семантика парсера: только build-стадия (строки до второго `FROM`);
//! `COPY --from=…` и COPY финальной стадии игнорируются. Каталог-источник
//! даёт префиксное членство по dest, файл с dest-каталогом — путь
//! dest+basename, файл с dest-файлом — точный путь dest. Не-литеральные
//! формы (`concat!(env!(…))`) пропускаются по построению — граница скана.
//! Запуск: cargo test -p uwuwu-server --test docker_build_context

use std::path::{Component, Path, PathBuf};

fn server_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Лексическая нормализация относительного пути (`.`/`..` без файловой системы).
fn normalize(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if !out.pop() => return None,
            Component::ParentDir => {}
            Component::Normal(s) => out.push(s),
            _ => return None,
        }
    }
    Some(out)
}

struct CopySet {
    exact: Vec<PathBuf>,
    prefixes: Vec<PathBuf>,
}

impl CopySet {
    fn contains(&self, rel: &Path) -> bool {
        self.exact.iter().any(|e| e == rel) || self.prefixes.iter().any(|p| rel.starts_with(p))
    }
}

/// Разобрать только build-стадию Dockerfile корня сервера.
fn build_stage_copies(root: &Path) -> CopySet {
    let text = std::fs::read_to_string(root.join("Dockerfile")).expect("Dockerfile читается");
    let mut set = CopySet {
        exact: vec![],
        prefixes: vec![],
    };
    let mut froms = 0usize;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("FROM ") {
            froms += 1;
            if froms == 2 {
                break;
            }
            continue;
        }
        if froms == 0 || !t.starts_with("COPY ") || t.contains("--from") {
            continue;
        }
        handle_copy(root, t, &mut set);
    }
    set
}

/// Одна COPY-строка build-стадии: источники — в точные пути/префиксы множества.
fn handle_copy(root: &Path, line: &str, set: &mut CopySet) {
    let toks: Vec<&str> = line
        .split_whitespace()
        .filter(|w| !w.starts_with("--"))
        .collect();
    if toks.len() < 3 {
        return;
    }
    let dest = toks[toks.len() - 1];
    let dest_is_dir = dest.ends_with('/') || dest == "." || dest == "./";
    for src in &toks[1..toks.len() - 1] {
        let src_clean = src.strip_prefix("./").unwrap_or(src);
        let dest_norm = normalize(Path::new(dest)).unwrap_or_default();
        if root.join(src_clean).is_dir() {
            set.prefixes.push(dest_norm);
        } else if dest_is_dir {
            let base = Path::new(src_clean)
                .file_name()
                .expect("у источника COPY есть basename");
            set.exact.push(dest_norm.join(base));
        } else {
            set.exact.push(dest_norm);
        }
    }
}

/// Рекурсивно собрать `*.rs` под каталогом.
fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Файлы скана: `src/` крейтов и ui, плюс `build.rs` каждого крейта и `ui/`.
fn scan_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in [
        "crates/domain/src",
        "crates/usecase/src",
        "crates/server/src",
        "ui/src",
    ] {
        collect_rs(&root.join(d), &mut out);
    }
    if let Ok(rd) = std::fs::read_dir(root.join("crates")) {
        for e in rd.flatten() {
            let b = e.path().join("build.rs");
            if b.is_file() {
                out.push(b);
            }
        }
    }
    let ui_build = root.join("ui/build.rs");
    if ui_build.is_file() {
        out.push(ui_build);
    }
    out
}

/// Test-only исключения (файл от корня, литерал): `config.rs` читает их
/// только в `cfg(test)` — в образ не компилятся.
const EXCEPTIONS: [(&str, &str); 2] = [
    (
        "crates/server/src/config.rs",
        "../../../config.example.toml",
    ),
    ("crates/server/src/config.rs", "../../../config.toml"),
];

#[test]
fn literal_includes_stay_inside_build_context() {
    let root = server_root();
    let root = std::fs::canonicalize(&root).expect("корень сервера существует");
    let copies = build_stage_copies(&root);
    assert!(
        !copies.exact.is_empty() || !copies.prefixes.is_empty(),
        "парсер не нашёл COPY в build-стадии Dockerfile"
    );
    let mut failures: Vec<String> = Vec::new();
    for file in scan_files(&root) {
        let rel_file = file
            .strip_prefix(&root)
            .expect("файл под корнем")
            .to_path_buf();
        let text = std::fs::read_to_string(&file).expect("файл скана читается");
        for needle in ["include_str!(\"", "include_bytes!(\""] {
            let mut rest = text.as_str();
            while let Some(pos) = rest.find(needle) {
                let lit_start = pos + needle.len();
                let Some(end) = rest[lit_start..].find('"') else {
                    break;
                };
                let lit = &rest[lit_start..lit_start + end];
                let abs = rest.as_ptr() as usize - text.as_ptr() as usize + pos;
                let line_no = text[..abs].matches('\n').count() + 1;
                rest = &rest[lit_start + end..];
                if EXCEPTIONS
                    .iter()
                    .any(|(f, l)| *f == rel_file.to_string_lossy() && *l == lit)
                {
                    continue;
                }
                let resolved = normalize(&rel_file.parent().unwrap_or(Path::new("")).join(lit));
                let ok = resolved.as_ref().is_some_and(|r| copies.contains(r));
                if !ok {
                    failures.push(format!(
                        "{}:{line_no}: {lit} -> {} вне build-контекста Dockerfile",
                        rel_file.display(),
                        resolved
                            .map(|r| r.display().to_string())
                            .unwrap_or_else(|| "<выход за корень>".into())
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "include вне build-контекста (uwuwu#2675):\n{}",
        failures.join("\n")
    );
}

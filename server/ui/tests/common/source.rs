//! Обходник исходников пакета для пинов структуры (токены макета,
//! тестовые швы): лёгкий, без харнесса — подключается точечно через
//! `#[path = "common/source.rs"] mod source;`.
use std::path::{Path, PathBuf};

/// Каталог `src` пакета; `UWUWU_TOKENS_SRC` переопределяет его — только
/// для доказательства «красный до правки» на дереве другой ветки, в CI
/// всегда src этого пакета.
pub fn src_dir() -> PathBuf {
    match std::env::var_os("UWUWU_TOKENS_SRC") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
    }
}

/// Все `.rs` под каталогом (рекурсивно), в порядке имён.
pub fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|e| e.expect("запись каталога").path())
        .collect();
    entries.sort();
    let mut out = Vec::new();
    for p in entries {
        if p.is_dir() {
            out.extend(rs_files(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

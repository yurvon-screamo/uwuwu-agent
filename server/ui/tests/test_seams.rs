//! Пин тестовых швов (аудит лэйаута, P0-5): debug-сидирование живёт под
//! фичей `test-support` — прод-сборка (wasm, без dev-таргетов) его не
//! компилирует. Пин читает источник: модуль сидов объявлен в lib.rs под
//! фичей, фича не входит ни в default, ни в другую фичу, каждый
//! `fn debug_…` вне модуля сидов стоит в блоке под
//! `feature = "test-support"` либо под нативным cfg мока
//! (`not(target_arch = "wasm32")`).

#[path = "common/source.rs"]
mod source;
use source::{rs_files, src_dir};

/// Атрибуты `#[…]`, стоящие непосредственно над элементом (комментарии
/// между ними не мешают, любая другая строка обрывает связь).
fn attrs_above(lines: &[&str], at: usize) -> String {
    let mut attrs = Vec::new();
    for line in lines[..at].iter().rev() {
        let t = line.trim_start();
        if t.starts_with("#[") {
            attrs.push(t);
        } else if !t.starts_with("//") && !t.is_empty() {
            break;
        }
    }
    attrs.join(" ")
}

fn gated(gate: &str) -> bool {
    gate.contains("feature = \"test-support\"") || gate.contains("not(target_arch = \"wasm32\")")
}

fn is_debug_fn(line: &str) -> bool {
    let head = line.trim_start();
    let is_fn = ["fn ", "pub fn ", "pub(crate) fn "]
        .iter()
        .any(|p| head.starts_with(p));
    is_fn && head.split("fn ").nth(1).unwrap_or("").starts_with("debug_")
}

/// Всякий `fn debug_…` — в gated-блоке: метод — под своими атрибутами
/// или атрибутами своего `impl`, свободная функция — под своими.
#[test]
fn debug_functions_live_only_in_gated_blocks() {
    let mut offenders = Vec::new();
    for path in rs_files(&src_dir()) {
        // Сам модуль сидов закрыт пином seeds_module_is_opt_in (lib.rs).
        if path.ends_with("app_seeds.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("исходник читается");
        let lines: Vec<&str> = text.lines().collect();
        let mut block_gate = String::new();
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with("impl ") || line.starts_with("mod ") {
                block_gate = attrs_above(&lines, i);
            } else if is_debug_fn(line) {
                let own = attrs_above(&lines, i);
                let method = line.starts_with("    ");
                if !gated(&own) && !(method && gated(&block_gate)) {
                    offenders.push(format!(
                        "{}:{}: debug-функция вне feature = \"test-support\"",
                        path.display(),
                        i + 1
                    ));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "{}", offenders.join("\n"));
}

#[test]
fn seeds_module_is_opt_in() {
    let lib = std::fs::read_to_string(src_dir().join("lib.rs")).expect("lib.rs");
    let lines: Vec<&str> = lib.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.trim() == "pub mod app_seeds;")
        .expect("модуль app_seeds объявлен в lib.rs");
    assert!(
        gated(&attrs_above(&lines, at)),
        "pub mod app_seeds; в lib.rs обязан стоять под #[cfg(feature = \"test-support\")]"
    );

    let cargo = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
    )
    .expect("Cargo.toml");
    let features = cargo
        .split("[features]")
        .nth(1)
        .and_then(|s| s.split('[').next())
        .expect("секция [features]");
    let leak = features
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .find(|l| l.contains("test-support") && !l.trim().starts_with("test-support ="));
    assert!(
        leak.is_none(),
        "test-support попала в default или в другую фичу — швы едут в прод-сборку: {leak:?}"
    );
    assert!(
        cargo.contains("features = [\"test-support\"]"),
        "дев-зависимость на себя с фичей test-support потеряна — тесты не видят сиды"
    );
}

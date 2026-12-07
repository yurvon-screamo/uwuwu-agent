//! Пины носителя промптов: методичка живёт в `agents/*.md`, сервер шлёт
//! данные, маркер и указатель. Дефы читаются по пути внутри репо, а не
//! через HOME-симлинк исполнителя (урок «тесты против машины»).
//! Клаузы, перенесённые из Rust-промптов в дефы (uwuwu#1647), закреплены
//! в этом семействе модулей: удаление клаузы из дефа должно делать тест
//! красным. Контракт шапки действует на каждом носителе.
//!
//! Носители разнесены по потребителю пина и лимиту строк (#1858, #2013):
//! - `def_pins` — пины конкретных дефов `agents/*.md`;
//! - `def_pins_dedup` — пины дедуп-срезов шага 5 дримера, вынесены под лимит 200 строк;
//! - `gate_pins` — кросс-дефовые гейты спавна и корневой канон AGENTS.md;
//! - `stage_carriers` — то, что сервер шлёт сам: маркеры стадий,
//!   контракт спавна, волны аналитика.

mod def_pins;
mod def_pins_dedup;
mod gate_pins;
mod stage_carriers;

fn agent_doc(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../agents")
        .join(format!("{name}.md"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("agent def {} unreadable: {e}", path.display()))
}

fn assert_clauses(doc: &str, agent: &str, clauses: &[&str]) {
    for clause in clauses {
        assert!(doc.contains(clause), "{agent}: клауза «{clause}» потеряна");
    }
}

/// uwuwu#2013: файл пина живёт, только пока родитель его подключил. Снятая
/// строка `mod` оставляет файл тестов на диске, но тест не исполняется:
/// семейство зелёное, а гарантия клаузы мертва. Гард сканирует каталог
/// носителей и требует объявление `mod <stem>;` отдельной строкой —
/// закомментированная строка и выключенный `#[cfg(any())] mod` не
/// засчитываются. Остаток, который гард не разбирает: `mod` внутри
/// многострочного блочного комментария.
#[test]
fn every_carrier_module_file_is_declared_in_parent() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pipeline");
    let root = dir.join("prompt_carrier_tests");
    let parent = dir.join("prompt_carrier_tests.rs");
    let parent_src = std::fs::read_to_string(&parent)
        .unwrap_or_else(|e| panic!("{} unreadable: {e}", parent.display()));
    let mut files: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{} unreadable: {e}", root.display()))
        .map(|entry| entry.expect("carrier dir entry unreadable"))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".rs"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "каталог носителей пуст: {}",
        root.display()
    );
    let declared: Vec<&str> = parent_src.lines().map(str::trim).collect();
    for name in files {
        let stem = name.trim_end_matches(".rs");
        let decl = format!("mod {stem};");
        let found = declared
            .iter()
            .any(|line| line.strip_prefix("pub ").unwrap_or(line).starts_with(&decl));
        assert!(
            found,
            "{name}: файл не подключён объявлением `{decl}` отдельной строкой — его тесты не исполняются"
        );
    }
}

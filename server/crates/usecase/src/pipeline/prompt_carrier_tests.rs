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

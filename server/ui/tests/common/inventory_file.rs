//! Единый разбор `tests/documentation/inventory.toml` (#2391, схема
//! v2): захват, регрессионная матрица и контракт полноты читают один
//! парсер. Обязательность полей по классам (screen/state/
//! no-visible-state/gap) утверждает контракт `doc_contract`.
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Debug, Deserialize, Clone)]
pub struct InventoryEntry {
    pub id: String,
    pub feature: String,
    pub class: String,
    pub cover: String,
    pub source: String,
    pub data: String,
    pub setup: String,
    pub seed: Option<String>,
    pub viewport: String,
    pub screenshot: Option<String>,
    pub tag: String,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct InventoryFile {
    state: Vec<InventoryEntry>,
}

pub fn inventory_entries() -> Vec<InventoryEntry> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation/inventory.toml");
    let text = std::fs::read_to_string(&path).expect("inventory.toml читается");
    toml::from_str::<InventoryFile>(&text)
        .expect("inventory.toml разбирается")
        .state
}

/// Имена PNG записей со снимками (screen/state) — единый каталог
/// `tests/snapshots/` (#2391, S1).
pub fn inventory_screenshots() -> BTreeSet<String> {
    inventory_entries()
        .into_iter()
        .filter_map(|e| e.screenshot)
        .collect()
}

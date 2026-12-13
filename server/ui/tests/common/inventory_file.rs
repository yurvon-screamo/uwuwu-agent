//! Единый разбор `tests/documentation/inventory.toml` (#2389): захват
//! и контракт полноты читают один парсер, поля записи сверяются
//! контрактом с DOC_SCREENS и сценариями.
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
pub struct InventoryEntry {
    pub id: String,
    pub feature: String,
    pub class: String,
    pub setup: String,
    pub viewport: String,
    pub screenshot: String,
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

pub fn inventory_screenshots() -> BTreeSet<String> {
    inventory_entries()
        .into_iter()
        .map(|e| e.screenshot)
        .collect()
}

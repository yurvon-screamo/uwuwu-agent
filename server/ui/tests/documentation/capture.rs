//! Захват PNG из сценариев (образец foilcap): имя снимка обязано быть
//! в инвентаре `tests/documentation/inventory.toml`, файл пишется в
//! `tests/doc_screenshots/`. Без GPU-адаптера снимок честно скипается
//! (логический режим NFT-1 #2371) — шаги без снимков идут всегда.

use std::path::Path;
use std::sync::OnceLock;

use super::world::UiWorld;

#[derive(serde::Deserialize)]
struct Entry {
    screenshot: Option<String>,
}

#[derive(serde::Deserialize)]
struct Inventory {
    state: Vec<Entry>,
}

fn check_in_inventory(root: &Path, name: &str) {
    static INVENTORY: OnceLock<Inventory> = OnceLock::new();
    let inventory = INVENTORY.get_or_init(|| {
        let text = std::fs::read_to_string(root.join("inventory.toml")).expect("inventory.toml");
        toml::from_str(&text).expect("разбор inventory.toml")
    });
    assert!(
        inventory
            .state
            .iter()
            .any(|s| s.screenshot.as_deref() == Some(name)),
        "снимок {name} отсутствует в inventory.toml"
    );
}

pub fn capture(world: &mut UiWorld, name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/documentation");
    let file = if name.ends_with(".png") {
        name.to_string()
    } else {
        format!("{name}.png")
    };
    check_in_inventory(&root, &file);
    let stem = file.strip_suffix(".png").unwrap_or(&file);
    world.ui().doc_snapshot(stem);
}

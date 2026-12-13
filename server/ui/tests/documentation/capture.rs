//! Захват PNG из сценариев (образец foilcap): имя снимка обязано быть
//! в инвентаре `tests/documentation/inventory.toml` (единый парсер
//! common), файл пишется в единый каталог `tests/snapshots/`
//! (#2391, S1). Без GPU-адаптера снимок честно скипается (NFT-1
//! #2371) — шаги без снимков идут всегда; в CI скипа нет.

use super::world::UiWorld;
use crate::common::inventory_screenshots;

pub fn capture(world: &mut UiWorld, name: &str) {
    let file = if name.ends_with(".png") {
        name.to_string()
    } else {
        format!("{name}.png")
    };
    assert!(
        inventory_screenshots().contains(&file),
        "снимок {file} отсутствует в inventory.toml"
    );
    let stem = file.strip_suffix(".png").unwrap_or(&file);
    world.ui().doc_snapshot(stem);
}

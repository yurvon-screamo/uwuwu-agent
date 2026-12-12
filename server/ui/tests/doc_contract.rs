//! Читающий контракт полноты документационного захвата (#2389):
//! множество PNG в `tests/doc_screenshots/` точно равно инвентарю
//! `DOC_SCREENS` из common и списку `screenshot` в
//! `tests/documentation/inventory.toml` (единый парсер common);
//! поля записи инвентаря сверяются: id = ствол снимка, viewport =
//! размер DOC_SCREENS, setup встречается фикстурой в сценариях,
//! feature непуста. Служебные файлы kittest отфильтрованы.
mod common;
use common::{inventory_entries, DOC_SCREENS};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn feature_text(feature: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/documentation/features")
        .join(format!("{feature}.feature"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("файл сценариев feature={feature} существует: {path:?}"))
}

/// Блок сценария, делающего снимок: текст от заголовка «Сценарий:»
/// до следующего заголовка, содержащий шаг захвата именно этого PNG.
fn snapshot_scenario_block(feature_text: &str, screenshot: &str) -> String {
    let needle = format!("снимок \"{screenshot}\"");
    feature_text
        .split("\n  Сценарий:")
        .find(|block| block.contains(&needle))
        .unwrap_or_else(|| panic!("сценарий снимка {screenshot} не найден"))
        .to_string()
}

#[test]
fn doc_screenshots_match_inventories_exactly() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/doc_screenshots");
    let mut actual: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("каталог захвата существует")
    {
        let entry = entry.expect("запись каталога");
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".png")
            || name.ends_with(".new.png")
            || name.ends_with(".old.png")
            || name.ends_with(".diff.png")
        {
            continue;
        }
        assert!(
            entry.metadata().expect("метаданные PNG").len() > 0,
            "{name} пустой"
        );
        actual.insert(name);
    }
    let expected: BTreeSet<String> = DOC_SCREENS
        .iter()
        .map(|s| format!("{}.png", s.name))
        .collect();
    assert_eq!(actual, expected, "PNG расходятся с DOC_SCREENS");

    let entries = inventory_entries();
    let screens: BTreeSet<String> = entries.iter().map(|e| e.screenshot.clone()).collect();
    assert_eq!(screens, expected, "inventory.toml расходится с DOC_SCREENS");

    for entry in &entries {
        let stem = entry
            .screenshot
            .strip_suffix(".png")
            .expect("имя снимка с .png");
        assert_eq!(
            entry.id, stem,
            "id записи расходится со снимком {}",
            entry.screenshot
        );
        assert!(
            ["screen", "state"].contains(&entry.class.as_str()),
            "class {} вне множества screen/state: {}",
            entry.id,
            entry.class
        );
        let screen = DOC_SCREENS
            .iter()
            .find(|s| s.name == stem)
            .unwrap_or_else(|| panic!("экран {} вне DOC_SCREENS", entry.id));
        let viewport = format!("{}x{}", screen.size.x as i32, screen.size.y as i32);
        assert_eq!(entry.viewport, viewport, "viewport записи {}", entry.id);
        // feature привязан к файлу, setup — к сценарию, делающему снимок.
        let block = snapshot_scenario_block(&feature_text(&entry.feature), &entry.screenshot);
        assert!(
            block.contains(&format!("фикстура \"{}\"", entry.setup)),
            "setup {} не та фикстура у сценария снимка {}",
            entry.setup,
            entry.id
        );
    }
}

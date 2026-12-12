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

fn feature_texts() -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation/features");
    let mut text = String::new();
    for entry in std::fs::read_dir(&dir).expect("каталог сценариев") {
        let path = entry.expect("запись каталога сценариев").path();
        if path.extension().is_some_and(|e| e == "feature") {
            text.push_str(&std::fs::read_to_string(&path).expect("сценарий читается"));
        }
    }
    text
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

    let features = feature_texts();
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
        assert!(!entry.feature.is_empty(), "пустой feature у {}", entry.id);
        let screen = DOC_SCREENS
            .iter()
            .find(|s| s.name == stem)
            .unwrap_or_else(|| panic!("экран {} вне DOC_SCREENS", entry.id));
        let viewport = format!("{}x{}", screen.size.x as i32, screen.size.y as i32);
        assert_eq!(entry.viewport, viewport, "viewport записи {}", entry.id);
        assert!(
            features.contains(&format!("фикстура \"{}\"", entry.setup)),
            "setup {} не встречается фикстурой в сценариях",
            entry.setup
        );
    }
}

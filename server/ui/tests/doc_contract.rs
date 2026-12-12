//! Читающий контракт полноты документационного захвата (#2389):
//! множество PNG в `tests/doc_screenshots/` точно равно инвентарю
//! `DOC_SCREENS` из common и списку `screenshot` в
//! `tests/documentation/inventory.toml`; служебные файлы kittest
//! (`.new.png`/`.old.png`/`.diff.png`) отфильтрованы, размеры ненулевые.
mod common;
use common::DOC_SCREENS;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn inventory_screenshots() -> BTreeSet<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation/inventory.toml");
    let text = std::fs::read_to_string(&path).expect("inventory.toml читается");
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("screenshot = "))
        .map(|v| v.trim().trim_matches('"').to_string())
        .collect()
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
    assert_eq!(
        inventory_screenshots(),
        expected,
        "inventory.toml расходится с DOC_SCREENS"
    );
}

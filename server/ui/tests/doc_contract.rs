//! Читающий контракт полноты документационного захвата (#2371):
//! множество PNG в `tests/doc_screenshots/` точно равно инвентарю
//! `DOC_SCREENS` из common, служебные файлы kittest
//! (`.new.png`/`.old.png`/`.diff.png`) отфильтрованы, размеры ненулевые.
mod common;
use common::DOC_SCREENS;
use std::collections::BTreeSet;
use std::path::PathBuf;

#[test]
fn doc_screenshots_match_inventory_exactly() {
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
        let size = entry.metadata().expect("метаданные PNG").len();
        assert!(size > 0, "{name} пустой");
        actual.insert(name);
    }
    let expected: BTreeSet<String> = DOC_SCREENS
        .iter()
        .map(|s| format!("{}.png", s.name))
        .collect();
    assert_eq!(
        actual, expected,
        "PNG захвата расходятся с инвентарём DOC_SCREENS"
    );
}

//! Привязка состояний инвентаря к эталонам дизайна (задача #2419).
//!
//! `design-references.toml` сопоставляет каждое состояние инвентаря с
//! эталонами в `design/` (или явной причиной отсутствия), а экраны
//! манифеста без состояния — с причиной в секции `design_only`
//! (двусторонний контракт: в uwuwu часть дизайна ещё не реализована).
//! Этот модуль падает единым списком проблем на отсутствующую или
//! пустую строку, ссылку вне манифеста, неучтённый экран манифеста
//! и дрейф блока «Эталоны дизайна» в документации фич.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::common::inventory_entries;

const START: &str = "<!-- references:generated -->";
const END: &str = "<!-- /references:generated -->";
const LINK_PREFIX: &str = "../../../../../design/";

#[derive(Debug, Deserialize)]
struct ReferenceTable {
    state: Vec<ReferenceRow>,
    #[serde(default)]
    design_only: Vec<DesignOnlyRow>,
}

#[derive(Debug, Deserialize)]
struct ReferenceRow {
    id: String,
    references: Option<Vec<String>>,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DesignOnlyRow {
    png: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    screens: BTreeMap<String, ManifestScreen>,
}

#[derive(Debug, Deserialize)]
struct ManifestScreen {
    png: Option<String>,
    title: String,
}

fn contour() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation")
}

fn design_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../design")
}

fn filled(row: &ReferenceRow) -> bool {
    row.references
        .as_ref()
        .is_some_and(|paths| !paths.is_empty())
        || row
            .reason
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty())
}

fn load_table() -> ReferenceTable {
    let text = fs::read_to_string(contour().join("design-references.toml"))
        .expect("design-references.toml");
    toml::from_str(&text).expect("design-references.toml разбирается")
}

fn load_manifest() -> Manifest {
    let text =
        fs::read_to_string(design_dir().join("manifest.json")).expect("design/manifest.json");
    serde_json::from_str(&text).expect("design/manifest.json разбирается")
}

fn manifest_pngs(manifest: &Manifest) -> BTreeSet<&str> {
    manifest
        .screens
        .values()
        .filter_map(|screen| screen.png.as_deref())
        .collect()
}

fn index_rows<'a>(
    table: &'a ReferenceTable,
    known: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> BTreeMap<&'a str, &'a ReferenceRow> {
    let mut by_id = BTreeMap::new();
    for row in &table.state {
        if !known.contains(row.id.as_str()) {
            problems.push(format!("таблица: строка неизвестного состояния {}", row.id));
        }
        if by_id.insert(row.id.as_str(), row).is_some() {
            problems.push(format!("таблица: дубль строки состояния {}", row.id));
        }
    }
    by_id
}

fn check_states(
    entries: &[crate::common::inventory_file::InventoryEntry],
    by_id: &BTreeMap<&str, &ReferenceRow>,
    manifest_pngs: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> BTreeSet<String> {
    let mut referenced = BTreeSet::new();
    for entry in entries {
        let Some(row) = by_id.get(entry.id.as_str()) else {
            problems.push(format!("нет строки таблицы для состояния {}", entry.id));
            continue;
        };
        if !filled(row) {
            problems.push(format!(
                "состояние {}: строка пуста (нет references и reason)",
                entry.id
            ));
        }
        for path in row.references.as_deref().unwrap_or_default() {
            if !manifest_pngs.contains(path.as_str()) {
                problems.push(format!(
                    "состояние {}: эталон {path} отсутствует в манифесте",
                    entry.id
                ));
            }
            referenced.insert(path.clone());
        }
    }
    referenced
}

fn check_design_only(
    table: &ReferenceTable,
    manifest_pngs: &BTreeSet<&str>,
    referenced: &BTreeSet<String>,
    problems: &mut Vec<String>,
) -> BTreeSet<String> {
    let mut covered = BTreeSet::new();
    for row in &table.design_only {
        if row.reason.trim().is_empty() {
            problems.push(format!("design_only {}: пустая причина", row.png));
        }
        if !manifest_pngs.contains(row.png.as_str()) {
            problems.push(format!("design_only {}: отсутствует в манифесте", row.png));
        }
        if referenced.contains(&row.png) {
            problems.push(format!(
                "design_only {}: экран также связан состоянием",
                row.png
            ));
        }
        if !covered.insert(row.png.clone()) {
            problems.push(format!("design_only {}: дубль строки", row.png));
        }
    }
    covered
}

fn check_coverage(
    manifest_pngs: &BTreeSet<&str>,
    referenced: &BTreeSet<String>,
    design_only: &BTreeSet<String>,
    problems: &mut Vec<String>,
) {
    for png in manifest_pngs {
        if !referenced.contains(*png) && !design_only.contains(*png) {
            problems.push(format!("экран манифеста не учтён: {png}"));
        }
    }
}

fn render_block(paths: &[String], titles: &BTreeMap<&str, &str>) -> String {
    let mut lines = vec!["## Эталоны дизайна".to_string(), String::new()];
    if paths.is_empty() {
        lines.push(
            "Эталоны ещё не заполнены в таблице соответствий (`design-references.toml`)."
                .to_string(),
        );
    }
    for path in paths {
        let fallback = Path::new(path)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(path.as_str());
        let title = titles.get(path.as_str()).copied().unwrap_or(fallback);
        lines.push(format!("![{title}]({LINK_PREFIX}{path})"));
    }
    lines.join("\n")
}

fn feature_block(text: &str, feature: &str, problems: &mut Vec<String>) -> Option<String> {
    let Some(start) = text.find(START) else {
        problems.push(format!("{feature}: нет маркера начала блока эталонов"));
        return None;
    };
    let rest = &text[start + START.len()..];
    let Some(end) = rest.find(END) else {
        problems.push(format!("{feature}: нет маркера конца блока эталонов"));
        return None;
    };
    Some(rest[..end].trim().to_string())
}

fn check_blocks(
    entries: &[crate::common::inventory_file::InventoryEntry],
    by_id: &BTreeMap<&str, &ReferenceRow>,
    manifest: &Manifest,
    problems: &mut Vec<String>,
) {
    let titles: BTreeMap<&str, &str> = manifest
        .screens
        .values()
        .filter_map(|screen| {
            screen
                .png
                .as_deref()
                .map(|png| (png, screen.title.as_str()))
        })
        .collect();
    let features: BTreeSet<&str> = entries.iter().map(|e| e.feature.as_str()).collect();
    for feature in features {
        let mut paths: Vec<String> = Vec::new();
        for entry in entries.iter().filter(|e| e.feature == feature) {
            for path in by_id
                .get(entry.id.as_str())
                .and_then(|row| row.references.as_deref())
                .unwrap_or_default()
            {
                if !paths.contains(path) {
                    paths.push(path.to_string());
                }
            }
        }
        let path = contour().join("features").join(format!("{feature}.md"));
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("документация фичи {feature} читается"));
        if let Some(actual) = feature_block(&text, feature, problems) {
            let expected = render_block(&paths, &titles);
            if actual != expected {
                problems.push(format!(
                    "{feature}: блок «Эталоны дизайна» отстал от таблицы (перезапусти generate_design_references.py)"
                ));
            }
        }
    }
}

#[test]
fn states_bind_to_design_references() {
    let entries = inventory_entries();
    let known: BTreeSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    let table = load_table();
    let manifest = load_manifest();
    let manifest_pngs = manifest_pngs(&manifest);
    let mut problems = Vec::new();
    let by_id = index_rows(&table, &known, &mut problems);
    let referenced = check_states(&entries, &by_id, &manifest_pngs, &mut problems);
    let design_only = check_design_only(&table, &manifest_pngs, &referenced, &mut problems);
    check_coverage(&manifest_pngs, &referenced, &design_only, &mut problems);
    check_blocks(&entries, &by_id, &manifest, &mut problems);
    assert!(
        problems.is_empty(),
        "привязка состояний к эталонам дизайна нарушена:\n{}",
        problems.join("\n")
    );
}

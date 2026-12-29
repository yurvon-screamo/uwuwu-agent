//! Пины носителя промптов: методичка живёт в `agents/*.md`, сервер шлёт
//! данные, маркер и указатель. Дефы читаются по пути внутри репо, а не
//! через HOME-симлинк исполнителя (урок «тесты против машины»).
//! Клаузы, перенесённые из Rust-промптов в дефы (uwuwu#1647), закреплены
//! в этом семействе модулей: удаление клаузы из дефа должно делать тест
//! красным. Контракт шапки действует на каждом носителе.
//!
//! Носители разнесены по потребителю пина и лимиту строк (#1858, #2013):
//! - `def_pins` — пины конкретных дефов `agents/*.md`;
//! - `def_pins_blob_route` — блоб-маршрут длинного отчёта (#2796);
//! - `def_pins_dedup` — пины дедуп-срезов шага 5 дримера, вынесены отдельным файлом для читаемости;
//! - `def_pins_test_review_return` — маршрут возврата после `request_changes` тест-ревьюера;
//! - `gate_pins` — кросс-дефовые гейты спавна и корневой канон AGENTS.md;
//! - `stage_carriers` — то, что сервер шлёт сам: маркеры стадий,
//!   контракт спавна, волны аналитика;
//! - `status_labels_2749` — метки статусов Low-only маршрута (#2749, тестер).

mod def_pins;
mod def_pins_blob_route;
mod def_pins_dedup;
mod def_pins_frontmatter_3356;
mod def_pins_package_3259;
mod def_pins_session_2791;
mod def_pins_test_review_return;
mod def_pins_verbatim_3090;
mod gate_pins;
mod stage_carriers;
mod status_labels_2749;

fn agent_doc(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../agents")
        .join(format!("{name}.md"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("agent def {} unreadable: {e}", path.display()))
}

/// uwuwu#2910: свёртка пробелов — перенос строки методички не рвёт пин
/// (ту же нормализацию несут bun-пины `lib/*.test.ts` и `def_pins_dedup`).
fn assert_clauses(doc: &str, agent: &str, clauses: &[&str]) {
    let flat = doc.split_whitespace().collect::<Vec<_>>().join(" ");
    for clause in clauses {
        let needle = clause.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(&needle),
            "{agent}: клауза «{clause}» потеряна"
        );
    }
}

/// Док в корне репо (AGENTS.md, скиллы, opencode.json — не из `agents/`):
/// поднят из `gate_pins` в родителя при пинах #2220/#2178 (uwuwu#2267),
/// чтобы носители вне `agents/` пинились тем же семейством.
fn repo_file(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("repo doc {} unreadable: {e}", path.display()))
}

/// uwuwu#2013: файл пина живёт, только пока родитель его подключил. Снятая
/// строка `mod` оставляет файл тестов на диске, но тест не исполняется:
/// семейство зелёное, а гарантия клаузы мертва.
///
/// Контракт носителя: голая строка `mod <stem>;` либо `pub mod <stem>;`.
/// Атрибут `#[…]` над объявлением (строки `//` и `///` при подъёме
/// пропускаются) объявлением не считается: `cfg` гард не вычисляет,
/// а `allow` и прочие кладутся внутрь файла носителя. `pub(crate) mod`
/// вне контракта — тоже красный: видимость в семействе одна.
///
/// Остатки, которые гард не разбирает: `mod` в тексте вне кода — блочный
/// комментарий или строковый литерал; блочный комментарий `/* … */` между
/// атрибутом и объявлением — отдельной строкой или перед `#[` в той же
/// строке (подъём останавливается на нём, атрибут не виден); атрибут,
/// растянутый на несколько строк (rustfmt переносит длинный `cfg(any(…))`:
/// над объявлением стоит `))]`, а не `#[`); носитель во вложенном каталоге
/// `prompt_carrier_tests/<имя>/` без подключения в промежуточном модуле.
#[test]
fn every_carrier_module_file_is_declared_in_parent() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pipeline");
    let root = dir.join("prompt_carrier_tests");
    let parent = dir.join("prompt_carrier_tests.rs");
    let parent_src = std::fs::read_to_string(&parent)
        .unwrap_or_else(|e| panic!("{} unreadable: {e}", parent.display()));
    let mut files: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{} unreadable: {e}", root.display()))
        .map(|entry| entry.expect("carrier dir entry unreadable"))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".rs"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "каталог носителей пуст: {}",
        root.display()
    );
    let declared: Vec<&str> = parent_src.lines().map(str::trim).collect();
    for name in files {
        let stem = name
            .strip_suffix(".rs")
            .expect("carrier file without .rs suffix");
        let decl = format!("mod {stem};");
        let found = (0..declared.len()).any(|i| {
            let bare = declared[i].strip_prefix("pub ").unwrap_or(declared[i]);
            let attributed = declared[..i]
                .iter()
                .rev()
                .find(|line| !line.is_empty() && !line.starts_with("//"))
                .is_some_and(|line| line.starts_with("#["));
            bare.starts_with(&decl) && !attributed
        });
        assert!(
            found,
            "{name}: файл не подключён голым объявлением `{decl}` (допустим префикс `pub `, атрибуты запрещены) — его тесты не исполняются"
        );
    }
}

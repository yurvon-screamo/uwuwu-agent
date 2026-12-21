//! Контракт полноты снимков против поверхности кода (#2391, S1/S2):
//! множество PNG в едином `tests/snapshots/` точно равно записям
//! screen/state инвентаря v2; поля записи сверяются по классам;
//! варианты enum `Tab` и вызовы модалок продакшн-кода обязаны быть
//! покрыты `cover`; ровно один `Window::new` — внутри `modal_window`;
//! IHDR каждого PNG равен viewport записи; рядом с каждым feature —
//! пользовательская проза по шаблону без технической лексики.
//! Привязка состояний к эталонам дизайна Stitch — модуль `references`
//! (#2419): двусторонняя таблица design-references.toml против манифеста.
//! Основной проводник по болям и его сквозные эпизоды — модуль
//! `user_guide` (#2428).
//! Печатает число сверенных снимков и список записей gap.
mod common;
#[path = "doc_contract/references.rs"]
mod references;
#[path = "doc_contract/user_guide.rs"]
mod user_guide;
#[path = "doc_contract/user_guide_matrix.rs"]
mod user_guide_matrix;
use common::inventory_entries;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn src_text() -> String {
    let mut text = String::new();
    let dir = manifest_dir().join("src");
    for entry in std::fs::read_dir(&dir).expect("каталог продакшн-кода существует")
    {
        let entry = entry.expect("запись каталога src");
        if entry.path().extension().is_some_and(|e| e == "rs") {
            let file = std::fs::read_to_string(entry.path()).expect("файл продакшн-кода читается");
            // Тестовые модули в тех же файлах в поверхность продакшн-кода
            // не входят: Window::new и source-символы меряются по прод-коду.
            let prod = match file.find("\n#[cfg(test)]") {
                Some(at) => &file[..at],
                None => &file,
            };
            text.push_str(prod);
            text.push('\n');
        }
    }
    text
}

fn feature_text(feature: &str) -> String {
    let path = manifest_dir()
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

/// Варианты enum `Tab` из продакшн-кода (app.rs): строки блока между
/// `enum Tab {` и закрывающей скобкой, обрезанные до первого пробела.
fn tab_variants(src: &str) -> Vec<String> {
    let start = src
        .find("enum Tab {")
        .expect("enum Tab существует в app.rs")
        + "enum Tab {".len();
    let block = &src[start..];
    let end = block.find('}').expect("закрытие enum Tab");
    block[..end]
        .split(',')
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphabetic()))
        .collect()
}

fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() >= 24, "PNG короче заголовка");
    let w = u32::from_be_bytes(bytes[16..20].try_into().expect("IHDR width"));
    let h = u32::from_be_bytes(bytes[20..24].try_into().expect("IHDR height"));
    (w, h)
}

#[test]
fn snapshots_match_inventory_and_code_surface() {
    let entries = inventory_entries();
    let src = src_text();

    // Уникальность id/tag и tag == id.
    let mut ids = BTreeSet::new();
    for e in &entries {
        assert!(ids.insert(e.id.clone()), "дубль id в инвентаре: {}", e.id);
        assert_eq!(e.tag, e.id, "tag обязан равняться id: {}", e.id);
        assert!(
            ["fixture", "inject"].contains(&e.data.as_str()),
            "data {} записи {} вне множества fixture/inject",
            e.data,
            e.id
        );
        assert!(
            src.contains(&e.source),
            "source {} записи {} не существует в продакшн-коде",
            e.source,
            e.id
        );
    }

    // Поля по классам.
    for e in &entries {
        match e.class.as_str() {
            "screen" | "state" => {
                assert!(
                    e.seed.is_some(),
                    "seed обязателен для {}: {}",
                    e.class,
                    e.id
                );
                let shot = e
                    .screenshot
                    .as_ref()
                    .unwrap_or_else(|| panic!("screenshot обязателен для {}: {}", e.class, e.id));
                assert_eq!(shot, &format!("{}.png", e.id), "имя снимка записи {}", e.id);
                assert!(
                    e.reason.is_none(),
                    "reason запрещён для {}: {}",
                    e.class,
                    e.id
                );
                let viewport = e.viewport.clone();
                let block = snapshot_scenario_block(&feature_text(&e.feature), shot);
                assert!(
                    block.contains(&format!("фикстура \"{}\"", e.setup)),
                    "setup {} не та фикстура у сценария снимка {}",
                    e.setup,
                    e.id
                );
                let _ = viewport;
            }
            "no-visible-state" | "gap" => {
                assert!(
                    e.screenshot.is_none(),
                    "screenshot запрещён для {}: {}",
                    e.class,
                    e.id
                );
                assert!(e.seed.is_none(), "seed запрещён для {}: {}", e.class, e.id);
                assert!(
                    e.reason.is_some(),
                    "reason обязателен для {}: {}",
                    e.class,
                    e.id
                );
                assert_eq!(e.viewport, "-", "viewport без снимка — прочерк: {}", e.id);
                if e.class == "no-visible-state" {
                    assert_eq!(e.setup, "none", "setup no-visible-state — none: {}", e.id);
                }
            }
            other => panic!("class {} записи {} вне множества", other, e.id),
        }
    }

    // Каталог PNG ровно равен снимкам инвентаря; IHDR равен viewport.
    let dir = manifest_dir().join("tests/snapshots");
    let mut actual: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("каталог снимков существует")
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
    let expected: BTreeSet<String> = entries
        .iter()
        .filter_map(|e| e.screenshot.clone())
        .collect();
    assert_eq!(actual, expected, "PNG расходятся с инвентарём v2");

    for e in entries.iter().filter(|e| e.screenshot.is_some()) {
        let bytes = std::fs::read(dir.join(e.screenshot.as_ref().unwrap())).expect("PNG читается");
        let (w, h) = png_size(&bytes);
        let (ew, eh) = e
            .viewport
            .split_once('x')
            .unwrap_or_else(|| panic!("viewport записи {} не WIDTHxHEIGHT", e.id));
        assert_eq!(
            (w.to_string(), h.to_string()),
            (ew.to_string(), eh.to_string()),
            "IHDR снимка {} не равен viewport записи",
            e.id
        );
    }
    eprintln!("doc_contract: сверено снимков: {}", expected.len());

    // Поверхность кода: варианты Tab покрыты cover.
    let covers: BTreeSet<String> = entries.iter().map(|e| e.cover.clone()).collect();
    for variant in tab_variants(&src) {
        assert!(
            covers.contains(&format!("Tab::{variant}")),
            "вариант Tab::{variant} без покрытия в инвентаре"
        );
    }
    // Вызовы модалок: ровно три modal_window суммарно по файлам
    // (#2937: модалка причины удалена, причина — в экшен-блоке)
    // модалок (модалки контура подключений #2375 живут в
    // connections_view.rs, устройств #2415 — в app_devices.rs;
    // новая задача и расписание вынесены в modals_new_task.rs /
    // modals_cron.rs под размерный канон, #2654 S9), каждая функция
    // покрыта cover.
    let calls: usize = [
        "src/modals.rs",
        "src/modals_new_task.rs",
        "src/modals_cron.rs",
    ]
    .iter()
    .map(|f| {
        std::fs::read_to_string(manifest_dir().join(f))
            .expect("файл модалки читается")
            .matches("modal_window(")
            .count()
    })
    .sum();
    assert_eq!(
        calls, 3,
        "вызовов modal_window по файлам модалок ровно три: {calls}"
    );
    for cover in [
        "modal:new-task",
        "modal:goal",
        "modal:cron",
        "modal:device",
        "modal:device-disconnect",
    ] {
        assert!(covers.contains(cover), "модалка без покрытия: {cover}");
    }
    // Ровно один Window::new по всему продакшн-коду, и он внутри тела
    // определения modal_window (от её сигнатуры до следующей функции
    // верхнего уровня того же файла) — порядок в тексте не засчитывается.
    assert_eq!(
        src.matches("Window::new").count(),
        1,
        "Window::new в продакшн-коде ровно один"
    );
    let widgets_src = std::fs::read_to_string(manifest_dir().join("src/widgets.rs"))
        .expect("widgets.rs читается");
    let window_at = widgets_src
        .find("Window::new")
        .expect("Window::new существует");
    let modal_fn_at = widgets_src
        .find("pub fn modal_window")
        .expect("определение modal_window существует");
    let after_fn = &widgets_src[modal_fn_at + "pub fn modal_window".len()..];
    // Граница тела — следующая функция любого уровня видимости или
    // начало #[cfg(test)]-модуля: Window::new ниже сигнатуры, но вне
    // тела, гард не пропускает (остаток low раунда ревью фикса).
    let next_fn_at = ["\npub fn ", "\npub(crate) fn ", "\nfn ", "\n#[cfg(test)]"]
        .iter()
        .filter_map(|needle| {
            after_fn
                .find(needle)
                .map(|i| modal_fn_at + "pub fn modal_window".len() + i)
        })
        .min()
        .unwrap_or(widgets_src.len());
    assert!(
        modal_fn_at < window_at && window_at < next_fn_at,
        "Window::new обязан жить внутри тела modal_window"
    );

    // Список пробелов печатается с причинами (пусто — хорошо).
    for e in entries.iter().filter(|e| e.class == "gap") {
        eprintln!(
            "doc_contract: пробел {} (setup {}): {}",
            e.id,
            e.setup,
            e.reason.as_deref().unwrap_or_default()
        );
    }
}

#[test]
fn feature_prose_exists_without_technical_vocabulary() {
    let features: BTreeSet<String> = inventory_entries()
        .iter()
        .map(|e| e.feature.clone())
        .collect();
    let forbidden = ["debug_", "harness", "kittest", "fixture"];
    for feature in &features {
        let path = manifest_dir()
            .join("tests/documentation/features")
            .join(format!("{feature}.md"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            panic!("пользовательская проза feature={feature} существует: {path:?}")
        });
        for heading in ["## Что это", "## Как пользоваться", "## Состояния"]
        {
            assert!(
                text.contains(heading),
                "шаблон прозы {feature}: нет заголовка {heading}"
            );
        }
        for word in forbidden {
            assert!(
                !text.contains(word),
                "проза {feature} содержит техническую лексику: {word}"
            );
        }
        // Ссылки-картинки прозы резолвятся от md в существующие файлы:
        // голое имя рядом с md битое при рендере репозитория.
        let features_dir = manifest_dir().join("tests/documentation/features");
        let mut rest = text.as_str();
        while let Some(open) = rest.find("](") {
            let after = &rest[open + 2..];
            let Some(close) = after.find(')') else {
                panic!("проза {feature}: незакрытая ссылка-картинка");
            };
            let target = &after[..close];
            let resolved = features_dir.join(target);
            assert!(
                resolved.is_file(),
                "проза {feature}: картинка {target} не резолвится из features/"
            );
            rest = &after[close + 1..];
        }
    }
}

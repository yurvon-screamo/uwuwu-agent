//! Пины тестера #2774 поверх пинов разработчика в `soft_breaks.rs` и
//! `markdown_render.rs`: формы определений `[label]: dest`, которых нет
//! в дословном списке разработчика (беспробельная и табуляционная формы
//! после `:`, сбалансированные скобки в назначении, экранированная
//! скобка и код-спан в метке, тематический разрыв и закрытый ATX как
//! закрывающие блок строки, CRLF, отступ 4 в продолжении, вложенные
//! цитата/список, дубли меток — все сверены с pulldown-cmark 0.13.6:
//! парсер эти определения собирает, значит сканер обязан копировать
//! дословно), негативный контроль ленивого продолжения цитаты (парсер
//! определение не собирает — вывод HEAD) и рендер-пины на слоях,
//! которых у разработчика нет: длинный контекст перед использованием
//! (рассинхрон ZWSP в метке), многострочное назначение (dest по
//! подсказке), image-reference и дубли определений (dest — первое).
mod common;

use common::{comment_row, task_card, UiTest};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use uwuwu_ui::soft_breaks::soft_breaks_markdown;

fn card(statement: &str, comment: Option<&str>) -> UiTest {
    let mut ui = UiTest::new(egui::vec2(1440.0, 1400.0));
    let s = statement.to_string();
    let c = comment.map(str::to_string);
    ui.seed(move |app| {
        let mut card = task_card(2774, "Reference-ссылки тестера");
        card.statement = s;
        card.result = "Итог.".into();
        if let Some(body) = c {
            card.comments = vec![comment_row(1, "owner", &body)];
        }
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    ui
}

fn link_labels(ui: &UiTest, needle: &str) -> Vec<String> {
    ui.harness
        .query_all_by_label_contains(needle)
        .filter(|n| n.accesskit_node().role() == Role::Link)
        .filter_map(|n| n.accesskit_node().label().map(|s| s.to_string()))
        .collect()
}

/// Дословные формы вне списка разработчика: вход равен выходу, ни
/// конверсии назначения, ни ZWSP в метке/назначении. Механизм —
/// `step_refdef`; выключение шага краснит все формы списка.
#[test]
fn tester_verbatim_definition_forms_outside_dev_list() {
    let verbatim: &[&str] = &[
        // Беспробельная и табуляционная формы после `:`.
        "[a]:https://example.com/x",
        "[a]:\thttps://example.com/x",
        "[a]:\n\thttps://example.com/x",
        // Сбалансированные скобки в назначении.
        "[a]: https://example.com/x_(y)",
        // Экранированная скобка и код-спан в метке.
        "[a\\]b]: https://example.com/x\n\nсм [a\\]b] конец",
        "[a `code` b]: https://example.com/x\n\n[a `code` b]",
        // Закрывающие блок строки на границах: тематический разрыв
        // из трёх `-` (два — setext-негатив разработчика, граница 3)
        // и закрытый ATX-заголовок.
        "---\n[a]: https://example.com/x",
        "## h ##\n[a]: https://example.com/x",
        // CRLF-форма с использованием следом.
        "[a]: https://example.com/x\r\n\r\n[a]",
        // Отступ 4 в продолжениях (граница `scan_space(4)`).
        "[a]:\n    https://example.com/x",
        "[a]: https://example.com/x\n    \"T\"",
        // Вложенные контейнеры.
        ">> [a]: https://example.com/x",
        "- - [a]: https://example.com/x",
        // Дубли одной метки: оба определения дословны (парсер берёт
        // первое — рендер-пин ниже).
        "[a]: https://first.example/x\n[a]: https://second.example/y",
    ];
    for input in verbatim {
        assert_eq!(soft_breaks_markdown(input), *input, "вход: {input:?}");
    }
}

/// Ленивое продолжение абзаца цитаты определением не является:
/// парсер не собирает, сканер не освобождает — вывод HEAD.
/// Механизм — блок-старт `step_refdef`; пропуск проверки
/// блок-старта краснит этот пин дословным выводом.
#[test]
fn tester_lazy_quote_continuation_is_not_spared() {
    assert_eq!(
        soft_breaks_markdown("> текст\n[a]: https://example.com/x"),
        "> текст\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
        "строка [a]: — продолжение абзаца цитаты, конверсия как на HEAD"
    );
}

/// Раскритикованный вторично баг на рендер-слое (#2774): использование
/// после длинного токена. На HEAD счётчик `word` в точке `[` уже
/// сброшен ZWSP-префиксом, и метка использования получала ZWSP в
/// другую позицию, чем метка определения от начала строки, — парсер
/// метки не сопоставлял. Механизм — `step_ref_label`; его выключение
/// краснит пин (узел перестаёт быть Link).
#[test]
fn tester_reference_usage_after_long_token_still_links() {
    let ui = card(
        "aaaaaaaaaaaaaaaa[very_long_label_here] работает.\n\n[very_long_label_here]: https://example.com/x",
        None,
    );
    assert_eq!(
        link_labels(&ui, "very_long_label_here"),
        vec!["very_long_label_here".to_string()],
        "использование после длинного токена — ссылка с исходной меткой"
    );
}

/// Многострочное назначение на рендер-слое (у разработчика — только
/// сканер-уровень): одного факта Link-узла мало — до фикса парсер
/// собирал ссылку и с мусорным dest `[https://…](<https://…>)`
/// (проверено тестерами прогоном pulldown-cmark на конвертированном
/// входе), поэтому пин — по подсказке dest, тем же приёмом, что у
/// dest-пинов разработчика и дублей ниже.
#[test]
fn tester_reference_multiline_dest_renders() {
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, cache: &mut egui_commonmark::CommonMarkCache| {
            ui.style_mut().url_in_tooltip = true;
            uwuwu_ui::widgets::markdown(
                ui,
                cache,
                "Ссылка [alpha] работает.\n\n[alpha]:\n  https://example.com/x",
            );
        },
        egui_commonmark::CommonMarkCache::default(),
    );
    harness.set_size(egui::vec2(900.0, 700.0));
    harness.run_steps(15);
    let node = harness
        .query_all_by_label("alpha")
        .find(|n| n.accesskit_node().role() == Role::Link)
        .expect("ссылка [alpha] с многострочным назначением не отрендерена Link-узлом");
    node.hover();
    harness.run_steps(8);
    let tooltip: Vec<String> = harness
        .query_all_by_label_contains("example.com/x")
        .filter_map(|n| n.accesskit_node().value().map(|v| v.to_string()))
        .collect();
    assert!(
        tooltip.iter().any(|v| v == "https://example.com/x"),
        "dest многострочного определения — исходное назначение: {tooltip:?}"
    );
}

/// Image-reference: оба использования (full и shortcut) рендерятся
/// картинками с исходным назначением в узле — назначение не
/// переписано сканером. Лейбл узла загрузки содержит URL во всех
/// состояниях (loading/failed), поэтому ассерт — по вхождению URL,
/// а не по точному тексту.
#[test]
fn tester_image_reference_keeps_original_destination() {
    let ui = card(
        "![alttext][alpha] и ![alpha] тут.\n\n[alpha]: https://example.com/x.png",
        None,
    );
    let images: Vec<String> = ui
        .harness
        .query_all_by_label_contains("example.com/x.png")
        .filter(|n| n.accesskit_node().role() == Role::Image)
        .filter_map(|n| n.accesskit_node().label().map(|s| s.to_string()))
        .collect();
    assert!(
        images.len() >= 2
            && images
                .iter()
                .all(|l| l.contains("https://example.com/x.png")),
        "оба image-reference — узлы Image с исходным dest: {images:?}"
    );
}

/// Дубли определений одной метки: рендер-dest — первое назначение
/// (парсер хранит первое); сканер не должен ни терять второе
/// определение молча, ни переписывать первое. Подсказка узла — тот
/// же приём, что у dest-пина разработчика.
#[test]
fn tester_duplicate_definition_keeps_first_destination() {
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, cache: &mut egui_commonmark::CommonMarkCache| {
            ui.style_mut().url_in_tooltip = true;
            uwuwu_ui::widgets::markdown(
                ui,
                cache,
                "Ссылка [alpha] работает.\n\n[alpha]: https://first.example/x\n[alpha]: https://second.example/y",
            );
        },
        egui_commonmark::CommonMarkCache::default(),
    );
    harness.set_size(egui::vec2(900.0, 700.0));
    harness.run_steps(15);
    let node = harness
        .query_all_by_label("alpha")
        .find(|n| n.accesskit_node().role() == Role::Link)
        .expect("ссылка [alpha] не отрендерена Link-узлом");
    node.hover();
    harness.run_steps(8);
    let tooltip: Vec<String> = harness
        .query_all_by_label_contains("example/x")
        .filter_map(|n| n.accesskit_node().value().map(|v| v.to_string()))
        .collect();
    assert!(
        tooltip.iter().any(|v| v == "https://first.example/x"),
        "dest при дублях — первое назначение: {tooltip:?}"
    );
}

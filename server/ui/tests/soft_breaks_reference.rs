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

use common::{card_with, link_labels};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use uwuwu_ui::soft_breaks::soft_breaks_markdown;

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

/// Использование после длинного токена (#2774, вторичный баг):
/// префикс из 16 `a` на границе `>= 16` в `push_soft_break`
/// обнуляет счётчик `word` на последнем `a`, поэтому до фикса
/// ZWSP в метке использования и метки определения встаёт в одну
/// позицию (после `very_long_`), pulldown-cmark метки
/// сопоставляет и ссылка рендерится — но с видимой меткой,
/// содержащей ZWSP (`very_long_\u{200b}label_here`, проверено
/// пробой на коде до фикса). Пин краснеет на точном ассерте
/// чистой метки; при выключенном только `step_ref_label`
/// (определение уже дословно) — уже на расхождении меток у
/// парсера. Механизм — `step_ref_label`.
#[test]
fn tester_reference_usage_after_long_token_still_links() {
    let ui = card_with(2774, "Reference-ссылки тестера", 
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
/// переписано сканером. Фикстура — data-URI без сети (ревью,
/// Low-3): загрузчик байтов для data-схемы в харнессе не
/// установлен, узел стабильно остается в failed-состоянии с URI
/// в доступном имени (проверено пробой), поэтому ассерт — по
/// вхождению URI назначения, а не по формулировке подсказки
/// загрузки.
#[test]
fn tester_image_reference_keeps_original_destination() {
    const DATA_URI: &str =
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=";
    let md = format!("![alttext][alpha] и ![alpha] тут.\n\n[alpha]: {DATA_URI}");
    let ui = card_with(2774, "Reference-ссылки тестера", &md, None);
    let images: Vec<String> = ui
        .harness
        .query_all_by_label_contains("data:image/png;base64,")
        .filter(|n| n.accesskit_node().role() == Role::Image)
        .filter_map(|n| n.accesskit_node().label().map(|s| s.to_string()))
        .collect();
    assert!(
        images.len() >= 2 && images.iter().all(|l| l.contains(DATA_URI)),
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

/// Тело с одиночными CR даёт тот же выход сканера, что и тело с LF
/// (#3042): на входе `soft_breaks_markdown` одиночный `\r`
/// нормализуется в `\n`. Набор — формы, которые держатся на механике
/// начала строки сканера (цитатный разделитель замкнутый, незамкнутый,
/// spaced; fence с bare-URL внутри; определение ссылки; сноска;
/// блочная картинка; thematic break). Дословные формы при этом
/// остаются дословными: CR-выход не содержит одиночных `\r`.
#[test]
fn soft_breaks_markdown_cr_body_matches_lf_body() {
    let fixtures: &[&str] = &[
        "До.\n\n> | Q | W |\n> | --- | ---\n> | кью | даблъю |\n\nАбзац после цитаты.",
        "До.\n\n> | Q | W |\n> |  ---  |  ---  |\n> | кью | даблъю |\n\nАбзац после цитаты.",
        "Текст https://example.com/very_long_path.\n\n```\nlet a = 1; https://example.com/very_long_path\n```\n\nХвост.",
        "См. [alpha] тут.\n\n[alpha]: https://example.com/x\n\nХвост.",
        "Сноска[^n].\n\n[^n]: текст сноски\n\nХвост.",
        "До.\n\n![alt](https://example.com/i.png)\n\nПосле.",
        "До.\n\n---\n\nПосле.",
    ];
    for lf in fixtures {
        let cr = lf.replace('\n', "\r");
        let want = soft_breaks_markdown(lf);
        let got = soft_breaks_markdown(&cr);
        assert_eq!(got, want, "CR-выход отличается от LF-выхода для {lf:?}");
        assert!(
            !got.contains('\r'),
            "в выходе для CR-тела {lf:?} остался одиночный \\r: {got:?}"
        );
    }
}

/// Смешанные переводы строк в одном теле (#3042, пин тестировщика):
/// пара `\r\n` сохраняется байт в байт, одиночный `\r` заменяется,
/// в том числе подряд с парой (`\r\r\n`: одиночный уходит, пара
/// остаётся) и в конце тела. Выход равен телу с заменёнными
/// одиночными CR; нулевая ширина разделителя сканера снята с обеих
/// сторон, её держит отдельный пин.
#[test]
fn tester_mixed_line_endings_keep_pairs_and_normalize_lone_cr() {
    let mixed = "До.\r\n\r\n> | Q | W |\r> | --- | --- |\n> | кью | даблъю |\r\r\n\rАбзац после цитаты.\r\n\rХвост.\r";
    let want = "До.\r\n\r\n> | Q | W |\n> | --- | --- |\n> | кью | даблъю |\n\r\n\nАбзац после цитаты.\r\n\nХвост.\n";
    let got = soft_breaks_markdown(mixed).replace('\u{200b}', "");
    assert_eq!(got, want, "смешанное тело {mixed:?}");
}

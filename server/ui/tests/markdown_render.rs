//! Рендер markdown-таблиц в карточке (#2744): компактный разделитель
//! `|---|---|` рисуется таблицей на поверхностях карточки (постановка и
//! комментарий), а таблица внутри blockquote не съедает и не склеивает
//! текст после себя. Пин уровня рендера: ячейки таблицы — отдельные
//! узлы доступности в одной строке и разных колонках.
mod common;

use common::{card_with, link_labels, UiTest};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};

const STATEMENT_TABLE: &str = "## Полный список проблем\n\n| Компонент | Проблема |\n|---|---|\n| K8s control plane | Истёкшие сертификаты |\n| VictoriaMetrics | Тома заполнены |";

const COMMENT_TABLE: &str =
    "Таблица в комментарии:\n\n| Сервис | Состояние |\n|---|---|\n| etcd | CrashLoop |";

fn cell_rect(ui: &UiTest, label: &str) -> egui::Rect {
    let mut nodes = ui.harness.query_all_by_label(label);
    let node = nodes
        .next()
        .unwrap_or_else(|| panic!("ячейка таблицы «{label}» не отрисована отдельной меткой"));
    assert!(
        nodes.next().is_none(),
        "метка «{label}» встречается больше одного раза"
    );
    node.rect()
}

fn has_label_contains(ui: &UiTest, needle: &str) -> bool {
    ui.harness
        .query_all_by_label_contains(needle)
        .next()
        .is_some()
}

/// Геометрия таблицы (#2586): заголовки в одной строке и разнесены по
/// колонкам, ячейка данных ниже заголовка, колонки выровнены.
fn assert_table(ui: &UiTest, left: &str, right: &str, data_l: &str, data_r: &str) {
    let hl = cell_rect(ui, left);
    let hr = cell_rect(ui, right);
    assert!(
        (hl.top() - hr.top()).abs() <= 1.5,
        "заголовки не в одной строке: {hl:?} vs {hr:?}"
    );
    assert!(
        hr.left() > hl.right(),
        "колонки налезают друг на друга: {hl:?} vs {hr:?}"
    );
    let dl = cell_rect(ui, data_l);
    let dr = cell_rect(ui, data_r);
    assert!(
        dl.top() > hl.bottom(),
        "строка данных выше заголовка: {dl:?} vs {hl:?}"
    );
    assert!(
        (dl.top() - dr.top()).abs() <= 1.5,
        "ячейки строки не в одной строке: {dl:?} vs {dr:?}"
    );
    assert!(
        (dl.left() - hl.left()).abs() <= 6.0,
        "первая колонка не выровнена: {dl:?} vs {hl:?}"
    );
    assert!(
        (dr.left() - hr.left()).abs() <= 6.0,
        "вторая колонка не выровнена: {dr:?} vs {hr:?}"
    );
}

#[test]
fn compact_table_renders_in_card_statement() {
    let ui = card_with(
        2740,
        "Препрод после отложенного осеннего релиза",
        STATEMENT_TABLE,
        None,
    );
    assert!(
        !has_label_contains(&ui, "|---|---|"),
        "разделитель таблицы остался сырым текстом"
    );
    assert_table(
        &ui,
        "Компонент",
        "Проблема",
        "K8s control plane",
        "Истёкшие сертификаты",
    );
}

#[test]
fn compact_table_renders_in_card_comment() {
    let ui = card_with(
        2740,
        "Препрод после отложенного осеннего релиза",
        "Постановка без таблицы.",
        Some(COMMENT_TABLE),
    );
    assert!(
        !has_label_contains(&ui, "|---|---|"),
        "разделитель таблицы остался сырым текстом"
    );
    assert_table(&ui, "Сервис", "Состояние", "etcd", "CrashLoop");
}

/// Таблица в blockquote не должна съедать хвост тела: абзац после неё
/// обязан остаться в дереве карточки. Дефект #2744: на ветке с фиксом
/// разделителя `> |---|---|` парсер отдаёт Tag::Table, blockquote-ветка
/// egui_commonmark 0.26 не зовёт table(), флаг is_table течёт и
/// следующий top-level блок уходит в parse_table.
#[test]
fn paragraph_after_blockquote_table_stays_visible() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза", 
        "До таблицы.\n\n> | Q | W |\n> |---|---|\n> | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        None,
    );
    assert!(
        has_label_contains(&ui, "Абзац после таблицы"),
        "текст после таблицы в blockquote пропал из карточки"
    );
}

/// Тот же дефект при следующей таблице: абзац после blockquote не
/// должен оказываться в одной строке с заголовками следующей таблицы и
/// сдвигаться в ячейку (left 226.0 против 218.6 обычного абзаца; порог
/// расхождения 1.0 px, опорный абзац — «До таблицы» той же карточки).
#[test]
fn paragraph_after_blockquote_table_stays_outside_next_table() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза", 
        "До таблицы.\n\n> | Q | W |\n> |---|---|\n> | кью | даблъю |\n\nАбзац после цитаты.\n\n| A | B |\n|---|---|\n| один | два |",
        None,
    );
    let before = ui
        .harness
        .query_all_by_label_contains("До таблицы")
        .next()
        .expect("опорный абзац «До таблицы» не найден")
        .rect();
    let after = ui
        .harness
        .query_all_by_label_contains("Абзац после цитаты")
        .next()
        .expect("абзац после blockquote-таблицы не найден")
        .rect();
    assert!(
        (after.left() - before.left()).abs() <= 1.0,
        "абзац после blockquote сдвинут в ячейку таблицы: left {} против {} (порог 1.0)",
        after.left(),
        before.left()
    );
}

/// Spaced-форма того же дефекта (#2790): разделитель `| --- | --- |`
/// длинного токена не имеет, ZWSP общий путь в него не вставляет —
/// на master разделитель доходит до парсера дословно, хвост после
/// цитаты съедается parse_table.
#[test]
fn paragraph_after_spaced_blockquote_table_stays_visible() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза",
        "До таблицы.\n\n> | Q | W |\n> | --- | --- |\n> | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        None,
    );
    assert!(
        has_label_contains(&ui, "Абзац после таблицы"),
        "текст после spaced-таблицы в blockquote пропал из карточки"
    );
}

/// Spaced-форма при следующей таблице (#2790): абзац после цитаты не
/// должен оказываться в строке-заголовке следующей таблицы (порог
/// 1.0 px, опорный абзац — «До таблицы» той же карточки, как в
/// компактном пине выше).
#[test]
fn paragraph_after_spaced_blockquote_table_stays_outside_next_table() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза",
        "До таблицы.\n\n> | Q | W |\n> | --- | --- |\n> | кью | даблъю |\n\nАбзац после цитаты.\n\n| A | B |\n|---|---|\n| один | два |",
        None,
    );
    let before = ui
        .harness
        .query_all_by_label_contains("До таблицы")
        .next()
        .expect("опорный абзац «До таблицы» не найден")
        .rect();
    let after = ui
        .harness
        .query_all_by_label_contains("Абзац после цитаты")
        .next()
        .expect("абзац после blockquote-таблицы не найден")
        .rect();
    assert!(
        (after.left() - before.left()).abs() <= 1.0,
        "абзац после spaced-blockquote сдвинут в ячейку таблицы: left {} против {} (порог 1.0)",
        after.left(),
        before.left()
    );
}

/// Формы цитатного разделителя не-spaced (#2790, пины тестировщика):
/// незамкнутая (`> | --- | ---`), вложенная цитата (`> > …`), без
/// ведущего пайпа (`> --- | ---`), с хвостовым пробелом после
/// закрывающего пайпа, с переводами строк CRLF, с отступом перед
/// `>`, двумя пробелами и табом после `>` — на до-фиксовом сканере
/// хвост после цитаты отсутствует в дереве (проверено на
/// `origin/master`-версии `soft_breaks.rs`), после фикса абзац на
/// месте. Формы CRLF и префиксов добавлены по ревью тестов.
#[test]
fn paragraph_after_quoted_table_forms_keeps_tail() {
    let forms: [(&str, &str); 9] = [
        (
            "незамкнутая",
            "До таблицы.\n\n> | Q | W |\n> | --- | ---\n> | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "вложенная цитата",
            "До таблицы.\n\n> > | Q | W |\n> > | --- | --- |\n> > | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "без ведущего пайпа",
            "До таблицы.\n\n> Q | W\n> --- | ---\n> кью | даблъю\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "хвостовый пробел",
            "До таблицы.\n\n> | Q | W |\n> | --- | --- | \n> | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "CRLF",
            "До таблицы.\r\n\r\n> | Q | W |\r\n> | --- | --- |\r\n> | кью | даблъю |\r\n\r\nАбзац после таблицы обязан остаться.",
        ),
        (
            "CR",
            "До таблицы.\r\r> | Q | W |\r> | --- | --- |\r> | кью | даблъю |\r\rАбзац после таблицы обязан остаться.",
        ),
        (
            "отступ перед цитатой",
            "До таблицы.\n\n   > | Q | W |\n   > | --- | --- |\n   > | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "два пробела после маркера",
            "До таблицы.\n\n>  | Q | W |\n>  | --- | --- |\n>  | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
        (
            "таб после маркера",
            "До таблицы.\n\n>\t| Q | W |\n>\t| --- | --- |\n>\t| кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
    ];
    let mut missing: Vec<&str> = Vec::new();
    for (name, body) in forms {
        let ui = card_with(
            2740,
            "Препрод после отложенного осеннего релиза",
            body,
            None,
        );
        if !has_label_contains(&ui, "Абзац после таблицы") {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "текст после таблицы в blockquote пропал из карточки в формах: {missing:?}"
    );
}

/// Alignment-форма при следующей таблице (#2790, пины тестировщика):
/// та же геометрия, что у spaced-пина выше; на до-фиксовом сканере
/// `left` хвоста 226.0 против опорных 218.59375, после фикса 218.59375.
#[test]
fn paragraph_after_alignment_blockquote_table_stays_outside_next_table() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза",
        "До таблицы.\n\n> | Q | W |\n> | :--- | ---: |\n> | кью | даблъю |\n\nАбзац после цитаты.\n\n| A | B |\n|---|---|\n| один | два |",
        None,
    );
    let before = ui
        .harness
        .query_all_by_label_contains("До таблицы")
        .next()
        .expect("опорный абзац «До таблицы» не найден")
        .rect();
    let after = ui
        .harness
        .query_all_by_label_contains("Абзац после цитаты")
        .next()
        .expect("абзац после blockquote-таблицы не найден")
        .rect();
    assert!(
        (after.left() - before.left()).abs() <= 1.0,
        "абзац после alignment-blockquote сдвинут в ячейку таблицы: left {} против {} (порог 1.0)",
        after.left(),
        before.left()
    );
}

/// Spaced-форма на поверхности комментария (#2790, пины тестировщика):
/// тот же `widgets::markdown`, но тело — комментарий; на до-фиксовом
/// сканере хвост отсутствует.
#[test]
fn paragraph_after_spaced_blockquote_table_in_comment_stays_visible() {
    let ui = card_with(
        2740,
        "Препрод после отложенного осеннего релиза",
        "Постановка без таблицы.",
        Some(
            "До таблицы.\n\n> | Q | W |\n> | --- | --- |\n> | кью | даблъю |\n\nАбзац после таблицы обязан остаться.",
        ),
    );
    assert!(
        has_label_contains(&ui, "Абзац после таблицы"),
        "текст после spaced-таблицы в blockquote пропал из комментария"
    );
}

/// Тело с одиночными CR на поверхности комментария (#3042): сканер
/// узнавал начало строки только по `\n`, цитатный разделитель уходил
/// в парсер дословно, хвост после цитаты пропадал; после нормализации
/// на входе `soft_breaks_markdown` тело идёт путём LF-тела.
#[test]
fn paragraph_after_cr_blockquote_table_in_comment_stays_visible() {
    let ui = card_with(
        2740,
        "Препрод после отложенного осеннего релиза",
        "Постановка без таблицы.",
        Some(
            "До таблицы.\r\r> | Q | W |\r> | --- | --- |\r> | кью | даблъю |\r\rАбзац после таблицы обязан остаться.",
        ),
    );
    assert!(
        has_label_contains(&ui, "Абзац после таблицы"),
        "текст после таблицы в blockquote пропал из комментария с переводами CR"
    );
}

/// Деревья рендера карточки для тел LF, CRLF и CR равны (#3042):
/// список узлов (роль, метка, прямоугольник) совпадает попарно для
/// трёх видов перевода строки. Тело собирает механику начала строки
/// сканера: цитатный разделитель, fence, определение ссылки, сноску,
/// thematic break и блочную картинку.
#[test]
fn markdown_line_endings_render_identically_trees() {
    let lf = "До.\n\n> | Q | W |\n> | --- | --- |\n> | кью | даблъю |\n\nАбзац после цитаты.\n\n```\nconst a = 1;\n```\n\n[alpha]: https://example.com/x\n\nСноска[^n] и [alpha].\n\n[^n]: текст\n\n---\n\n![alt](http://127.0.0.1/i.png)";
    let crlf = lf.replace('\n', "\r\n");
    let cr = lf.replace('\n', "\r");
    let trees: Vec<Vec<String>> = [lf, crlf.as_str(), cr.as_str()]
        .into_iter()
        .map(tree_of)
        .collect();
    assert!(
        !trees[0].is_empty(),
        "дерево LF-тела пусто — обход узлов не собрал карточку"
    );
    for (name, other) in [("CRLF", &trees[1]), ("CR", &trees[2])] {
        let diff: Vec<String> = trees[0]
            .iter()
            .zip(other.iter())
            .filter(|(a, b)| a != b)
            .take(5)
            .map(|(a, b)| format!("LF {a} против {name} {b}"))
            .collect();
        assert!(
            trees[0] == *other,
            "дерево {name}-тела отличается от LF: узлов {} против {}, расхождения {diff:?}",
            other.len(),
            trees[0].len()
        );
    }
}

/// Список узлов карточки: роль, метка, прямоугольник с точностью до
/// 0.5 px (раскладка в пунктах), в порядке обхода дерева доступности.
fn tree_of(body: &str) -> Vec<String> {
    let ui = card_with(
        2740,
        "Препрод после отложенного осеннего релиза",
        body,
        None,
    );
    let mut out = Vec::new();
    fn walk(node: egui_kittest::kittest::AccessKitNode<'_>, out: &mut Vec<String>) {
        let rect = node.bounding_box().map(|r| {
            format!(
                "[{:.1},{:.1} {:.1}x{:.1}]",
                r.x0,
                r.y0,
                r.width(),
                r.height()
            )
        });
        out.push(format!("{:?} {:?} {:?}", node.role(), node.label(), rect));
        for child in node.children() {
            walk(child, out);
        }
    }
    walk(ui.harness.root().accesskit_node(), &mut out);
    out
}

/// Сканер понижает цитатный разделитель без ведущего пайпа (#2790,
/// пин тестировщика): точная строка выхода продовой
/// `soft_breaks_markdown`.
#[test]
fn quoted_delimiter_without_leading_pipe_degrades_to_text() {
    assert_eq!(
        uwuwu_ui::soft_breaks::soft_breaks_markdown("> --- | ---"),
        "> --- | ---\u{200b}"
    );
}

/// Сканер понижает цитатный разделитель в пункте списка (#2790, пин
/// тестировщика): точная строка выхода продовой `soft_breaks_markdown`.
#[test]
fn quoted_delimiter_in_list_item_degrades_to_text() {
    assert_eq!(
        uwuwu_ui::soft_breaks::soft_breaks_markdown("> - | --- | --- |"),
        "> - | --- | --- \u{200b}|"
    );
}

/// Сканер понижает цитатный разделитель в строке CRLF (#2790, пин
/// тестировщика по ревью тестов): срез `\r` в `quoted_delimiter_zwsp_pos`
/// — часть механизма фикса; без него строка не проходит зеркало
/// разделителя и уходит в парсер дословно.
#[test]
fn quoted_delimiter_crlf_line_degrades_to_text() {
    assert_eq!(
        uwuwu_ui::soft_breaks::soft_breaks_markdown("> | --- | --- |\r\n"),
        "> | --- | --- \u{200b}|\r\n"
    );
}

/// Reference-ссылки рендерятся ссылками (#2774): определение
/// `[alpha]: https://example.com/x` не ломается предрендерной
/// перезаписью bare-URL — shortcut-, collapsed- и full-использования
/// становятся Link-узлами. Контрольные обратные формы: bare-URL в
/// хвосте сноски остаётся кликабельной ссылкой, а строка
/// `[gamma]: …` — продолжение абзаца сноски (определение не
/// собирается, URL конвертируется сканером в ссылку).
#[test]
fn reference_links_render_in_card_statement() {
    let ui = card_with(2740, "Препрод после отложенного осеннего релиза", 
        "Ссылка [alpha] и полная [beta][alpha] и свёрнутая [alpha][] работают.\n\n[alpha]: https://example.com/x\n\nСноска[^note] тут.\n\n[^note]: текст https://example.com/very_long_path\n\n[^bad]: текст\n[gamma]: https://example.com/y\n\n[gamma] текстом и сноска[^bad].",
        None,
    );
    let alpha_links = link_labels(&ui, "alpha");
    assert!(
        alpha_links.len() >= 2 && alpha_links.iter().all(|l| l == "alpha"),
        "shortcut/collapsed [alpha] должны быть ссылками: {alpha_links:?}"
    );
    assert_eq!(
        link_labels(&ui, "beta"),
        vec!["beta".to_string()],
        "full-reference [beta][alpha] должна быть ссылкой"
    );
    assert!(
        link_labels(&ui, "gamma").is_empty(),
        "определение-продолжение абзаца сноски не собирается: {:?}",
        link_labels(&ui, "gamma")
    );
    assert!(
        link_labels(&ui, "com/x").is_empty(),
        "назначение определения не рендерится ссылкой: {:?}",
        link_labels(&ui, "com/x")
    );
    let footnote_url = link_labels(&ui, "very_");
    assert!(
        footnote_url
            .iter()
            .any(|l| l.contains("very_") && l.contains("long_path")),
        "bare-URL в хвосте сноски сконвертирован в ссылку: {footnote_url:?}"
    );
    let converted = link_labels(&ui, "https://");
    assert!(
        converted.iter().any(|l| l.ends_with("/y")),
        "bare-URL строки-продолжения сконвертирован: {converted:?}"
    );
}

/// Фактический dest reference-ссылок (#2774, ревью Common-1): подсказка
/// при наведении на узел ссылки несёт исходное назначение определения.
/// На HEAD-выходе dest — мусорная перезапись
/// `[https://…](<https://…>)`, и этот пин красный. Прямой рендер
/// продового `widgets::markdown` (тот же вход, что у карточки), потому
/// что клик по markdown-ссылкам в карточном харнессе не доходит до
/// виджета, а стиль подсказки задаётся только в кадре.
#[test]
fn reference_link_destination_is_original_url() {
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, cache: &mut egui_commonmark::CommonMarkCache| {
            ui.style_mut().url_in_tooltip = true;
            uwuwu_ui::widgets::markdown(
                ui,
                cache,
                "Ссылка [alpha] и полная [beta][alpha] работают.\n\n[alpha]: https://example.com/x",
            );
        },
        egui_commonmark::CommonMarkCache::default(),
    );
    harness.set_size(egui::vec2(900.0, 700.0));
    harness.run_steps(15);
    for visible in ["alpha", "beta"] {
        let node = harness
            .query_all_by_label(visible)
            .find(|n| n.accesskit_node().role() == Role::Link)
            .unwrap_or_else(|| panic!("ссылка [{visible}] не отрендерена Link-узлом"));
        node.hover();
        harness.run_steps(8);
        let tooltip: Vec<String> = harness
            .query_all_by_label_contains("example.com/x")
            .filter_map(|n| n.accesskit_node().value().map(|v| v.to_string()))
            .collect();
        assert!(
            tooltip.iter().any(|v| v == "https://example.com/x"),
            "dest [{visible}] — исходное назначение, подсказка: {tooltip:?}"
        );
    }
}

/// #3130 (скриншот владельца): таблица с короткой колонкой 1 и длинными
/// ячейками колонки 2 на узкой ширине карточки — данные колонки 1 не
/// должны залезать под колонку 2.
#[test]
fn wide_second_column_does_not_overlap_first() {
    let statement = "| Вопрос | Решение |\n|---|---|\n| Форматы | png и jpeg; остальное отказ с причиной дальше очень длинный текст ячейки который не помещается в ширину карточки и обязан переноситься |\n| Хранение | файл в воркспейсе решения, в истории и сторе только метаданные без переноса тоже длинная строка |";
    let mut ui = UiTest::new(egui::vec2(720.0, 1400.0));
    let st = statement.to_string();
    ui.seed(move |app| {
        let mut card = common::task_card(3130, "Ввод картинок");
        card.statement = st;
        card.result = "Итог.".into();
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    let d1 = cell_rect(&ui, "Форматы");
    let d2 = cell_rect(&ui, "png и jpeg; остальное отказ с причиной дальше очень длинный текст ячейки который не помещается в ширину карточки и обязан переноситься");
    let h1 = cell_rect(&ui, "Вопрос");
    let h2 = cell_rect(&ui, "Решение");
    // Колонки не налазят: данные колонки 1 целиком левее колонки 2,
    // заголовки в одной строке, длинная ячейка колонки 2 перенесена
    // внутри ширины карточки (вьюпорт 720), а не уехала за край.
    assert!(
        d1.right() < d2.left(),
        "данные колонки 1 залезают под колонку 2: {d1:?} vs {d2:?}"
    );
    assert!(
        h1.right() < h2.left(),
        "заголовки налезают: {h1:?} vs {h2:?}"
    );
    assert!(
        (h1.top() - h2.top()).abs() <= 1.5,
        "заголовки не в одной строке: {h1:?} vs {h2:?}"
    );
    assert!(
        d2.bottom() > d1.bottom(),
        "длинная ячейка колонки 2 не перенесена: {d1:?} vs {d2:?}"
    );
    assert!(
        d2.right() <= 720.0,
        "ячейка колонки 2 за правым краем карточки: {d2:?}"
    );
}

/// #3148: prose после таблицы переносится внутри ширины панели, а не
/// по расширенной Grid'ом ширине за правый край (скриншот владельца,
/// карточка #3108). Правый край панели — кнопка «Вложение» её шапки.
#[test]
fn text_after_table_wraps_inside_panel_3148() {
    let after = "Абзац после таблицы: очень длинная строка текста которая никак не помещается в ширину карточки и обязана переноситься на несколько строк внутри доступной ширины иначе она уедет за правый край экрана";
    let statement = format!("| Вопрос | Решение |\n|---|---|\n| Форматы | png и jpeg; остальное отказ с причиной дальше очень длинный текст ячейки который не помещается в ширину карточки и обязан переноситься |\n\n{after}\n\n- буллет после таблицы: также очень длинная строка которая обязана переноситься внутри ширины карточки а не ехать за правый край экрана");
    let mut ui = UiTest::new(egui::vec2(720.0, 1400.0));
    let st = statement.clone();
    ui.seed(move |app| {
        let mut card = common::task_card(3148, "Врап после таблицы");
        card.statement = st;
        card.result = "Итог.".into();
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    let after_rect = cell_rect(&ui, after);
    let bullet_rect = ui
        .harness
        .query_all_by_label_contains("буллет после таблицы")
        .next()
        .expect("буллет отрисован")
        .rect();
    let panel_right = ui
        .harness
        .query_all_by_label_contains("Вложение")
        .last()
        .expect("кнопка вложения панели отрисована")
        .rect()
        .right();
    assert!(
        after_rect.right() <= panel_right + 1.0,
        "абзац после таблицы за правым краем панели: {after_rect:?} > {panel_right}"
    );
    assert!(
        bullet_rect.right() <= panel_right + 1.0,
        "буллет после таблицы за правым краем панели: {bullet_rect:?} > {panel_right}"
    );
    assert!(
        after_rect.bottom() - after_rect.top() > 40.0,
        "абзац не перенесён на несколько строк: {after_rect:?}"
    );
}

/// #3176: двухстрочная ячейка на широкой карточке — вторая строка не
/// перекрывается следующей строкой (скриншот владельца). Аллокационные
/// rect-ы баг не видят (paint выходит за аллокацию при horizontal-
/// обёртке ячейки), поэтому пин визуальный: снимок карточки 2400px.
/// Ячейка рендерится вертикальной обёрткой (widgets::table_cell).
#[test]
fn wrapped_cell_row_height_probe() {
    let statement = "| Механизм | Значение | Где |\n|---|---|---|\n| Бюджет ядра урока | 22 карты | `lesson_builder/mod.rs:17`, `MAX_LESSON_SIZE` |\n| Премьеры примеров | до 15 за урок, по одной на слово в освоении или свободной очереди | `example_companions.rs:25`, `MAX_EXAMPLE_COMPANIONS_PER_LESSON` |\n| Повторы примеров | до 5 за урок | `example_companions.rs:135`, `MAX_DUE_EXAMPLES_PER_LESSON` |\n| Новые якорные фразы | 2 × новые слова в день, на каждый урок | `value_objects.rs:360-367`, `new_phrases_per_lesson`, `TOTAL_NEW_PHRASES` |\n| На одно слово-якорь | до 2 фраз | `interleave.rs:7`, `INTERLEAVED_PHRASES_PER_WORD` |";
    let mut ui = UiTest::new(egui::vec2(2400.0, 1800.0));
    let st = statement.to_string();
    ui.seed(move |app| {
        let mut card = common::task_card(3176, "Высота строки");
        card.statement = st;
        card.result = "Итог.".into();
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    // Снимок — в fixtures3176 (не snapshots/: там только инвентарные экраны,
    // doc_contract сверяет каталог с inventory.toml дословно).
    let _serial = common::snapshot_serial_lock();
    let options = egui_kittest::SnapshotOptions::new().output_path("tests/fixtures3176");
    ui.harness
        .try_snapshot_options("rowh3176wide", &options)
        .unwrap_or_else(|e| panic!("rowh3176wide snapshot failed: {e}"));
}

/// #3228: длинный URL в комментарии на широкой карточке — снимок-пин
/// (фикстура вне инвентарного каталога, как rowh3176wide).
#[test]
fn long_url_in_comment_wide_card_3228() {
    let url = "https://uwuwu-server-data.example.dev/blobs/origa/3228/7f3d7d2a-add-words-audio-two-record-buttons.jpg?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=tid_tMuprRfaSCHnSxuCGzrvjWsHQDPbnPdkRJPjDWHzxgll_uAvAi%2F20261227%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20261227T030451Z&X-Amz-Expires=604800&X-Amz-SignedHeaders=host&X-Amz-Signature=5744929abab1a36a53a064d87d4d6833061";
    let comment = format!("Скриншот владельца, Android, 2026-12-27: экран «Добавить слова», вкладка «Аудио», кнопки «Записать с микрофона» и ниже «Записать». Результат blob_put: {{\"content\": [{{\"text\": \"key: blobs/origa/3228/7f3d7d2a-add-words-audio-two-record-buttons.jpg\\nURL (TTL 604800 s):\n{url}\"}}]}}");
    let mut ui = UiTest::new(egui::vec2(2400.0, 1800.0));
    let c = comment.clone();
    ui.seed(move |app| {
        let mut card = common::task_card(3228, "Длинный URL");
        card.statement = "Постановка.".into();
        card.result = "Итог.".into();
        card.comments = vec![common::comment_row(1, "owner", &c)];
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    let _serial = common::snapshot_serial_lock();
    let options = egui_kittest::SnapshotOptions::new().output_path("tests/fixtures3176");
    ui.harness
        .try_snapshot_options("url3228wide", &options)
        .unwrap_or_else(|e| panic!("url3228wide snapshot failed: {e}"));
}

/// uwuwu#3208: тело реальной карточки прода (фикстура tests/fixtures3208 —
/// кириллица, таблица в середине с многострочными ячейками, абзацы до,
/// между и после таблиц) рендерится без паники на 720 и 2400; тексты всех
/// трёх абзацев и геометрия обеих таблиц на месте. Пин снимка — только
/// 2400 (вне инвентарного каталога, как fixtures3176).
#[test]
fn real_card_body_renders_at_720_and_2400_3208() {
    let body = include_str!("fixtures3208/card-body.md").to_string();
    for width in [720.0f32, 2400.0] {
        let mut ui = UiTest::new(egui::vec2(width, 1800.0));
        let st = body.clone();
        ui.seed(move |app| {
            let mut card = common::task_card(3208, "Реальное тело карточки");
            card.statement = st;
            card.result = "Итог.".into();
            app.debug_seed_card(card);
            app.debug_set_comment_filter("user");
        });
        ui.harness.run_steps(30);
        ui.settle();
        for marker in [
            "ВЕРХНИЙ абзац маркер3208",
            "СРЕДНИЙ абзац маркер3208",
            "НИЖНИЙ абзац маркер3208",
        ] {
            assert!(
                has_label_contains(&ui, marker),
                "ширина {width}: текст «{marker}» потерян при рендере"
            );
        }
        assert_table(&ui, "Механизм", "Значение", "Бюджет ядра урока", "22 карты");
        assert_table(&ui, "Сервис", "Состояние", "etcd", "CrashLoop");
        if width > 1000.0 {
            let _serial = common::snapshot_serial_lock();
            let options = egui_kittest::SnapshotOptions::new().output_path("tests/fixtures3208");
            ui.harness
                .try_snapshot_options("realcard3208wide", &options)
                .unwrap_or_else(|e| panic!("realcard3208wide snapshot failed: {e}"));
        }
    }
}


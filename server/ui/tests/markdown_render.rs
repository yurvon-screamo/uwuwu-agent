//! Рендер markdown-таблиц в карточке (#2744): компактный разделитель
//! `|---|---|` рисуется таблицей на поверхностях карточки (постановка и
//! комментарий), а таблица внутри blockquote не съедает и не склеивает
//! текст после себя. Пин уровня рендера: ячейки таблицы — отдельные
//! узлы доступности в одной строке и разных колонках.
mod common;

use common::{comment_row, task_card, UiTest};
use egui_kittest::kittest::Queryable;

const STATEMENT_TABLE: &str = "## Полный список проблем\n\n| Компонент | Проблема |\n|---|---|\n| K8s control plane | Истёкшие сертификаты |\n| VictoriaMetrics | Тома заполнены |";

const COMMENT_TABLE: &str =
    "Таблица в комментарии:\n\n| Сервис | Состояние |\n|---|---|\n| etcd | CrashLoop |";

fn card(statement: &str, comment: Option<&str>) -> UiTest {
    let mut ui = UiTest::new(egui::vec2(1440.0, 1400.0));
    let s = statement.to_string();
    let c = comment.map(str::to_string);
    ui.seed(move |app| {
        let mut card = task_card(2740, "Препрод после отложенного осеннего релиза");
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
    let ui = card(STATEMENT_TABLE, None);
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
    let ui = card("Постановка без таблицы.", Some(COMMENT_TABLE));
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
    let ui = card(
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
    let ui = card(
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

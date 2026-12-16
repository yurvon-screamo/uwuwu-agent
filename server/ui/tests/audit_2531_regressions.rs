//! Регрессионные пины свежего аудита UI против design/ (#2531):
//! ассерты на классы, которые снимок не ловит надёжно (порядок
//! кнопок по геометрии дерева доступности, форматы PR/cron,
//! подписи секций и статусов, текст ошибки логина, фаза глитча).
//! Написаны красными до правок рендера (S0/S9 плана #2531).

mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::Queryable;

/// Прямоугольник ПЕРВОГО узла по подстроке метки (списки дают
/// несколько одноимённых узлов — get_by_* паникует).
fn first_rect(ui: &UiTest, needle: &str) -> egui::Rect {
    ui.harness
        .query_all_by_label_contains(needle)
        .next()
        .unwrap_or_else(|| panic!("узел «{needle}» не найден"))
        .rect()
}

/// S5: текст ошибки логина — серверная форма контракта («Неверный
/// логин или пароль») + остаток из attempts_left с плюрализацией;
/// 429 — «Слишком много попыток. Повторите через N сек» из retry_after.
#[test]
fn login_error_text_uses_attempts_left_and_retry_after() {
    assert_eq!(
        uwuwu_ui::api::login_error_text(
            "HTTP 401: {\"error\":\"Неверный логин или пароль\",\"attempts_left\":2}"
        ),
        "Неверный логин или пароль. Осталось 2 попытки."
    );
    assert_eq!(
        uwuwu_ui::api::login_error_text(
            "HTTP 401: {\"error\":\"Неверный логин или пароль\",\"attempts_left\":1}"
        ),
        "Неверный логин или пароль. Осталось 1 попытка."
    );
    assert_eq!(
        uwuwu_ui::api::login_error_text(
            "HTTP 401: {\"error\":\"Неверный логин или пароль\",\"attempts_left\":5}"
        ),
        "Неверный логин или пароль. Осталось 5 попыток."
    );
    assert_eq!(
        uwuwu_ui::api::login_error_text(
            "HTTP 429: {\"error\":\"rate limited\",\"retry_after\":42}"
        ),
        "Слишком много попыток. Повторите через 42 сек."
    );
}

/// S1: фаза глитч-заголовка по кейфреймам эталона (период 5.5s):
/// вне всплесков копий нет; в окне 92–96% мятная копия opacity 0.8
/// со сдвигом (−2,+1) на 92% и (2,−1) на 94%; голубая — 93%/95%.
#[test]
fn glitch_phase_matches_etalon_keyframes() {
    let calm = uwuwu_ui::theme::glitch_phase(1.0, false);
    assert!(calm.mint.is_none(), "0–91% периода: мятной копии нет");
    assert!(calm.sky.is_none(), "голубой копии до 93% нет");

    let at = |frac: f32| uwuwu_ui::theme::glitch_phase(5.5 * frac, false);
    let m92 = at(0.92).mint.expect("92%: мятная копия видна");
    assert!((m92.opacity - 0.8).abs() < 0.01, "opacity {m92:?}");
    let near = |copy: &uwuwu_ui::theme::GlitchCopy,
                dx: f32,
                dy: f32,
                top: f32,
                bottom: f32,
                what: &str| {
        assert!(
            (copy.dx - dx).abs() < 0.01
                && (copy.dy - dy).abs() < 0.01
                && (copy.clip_top - top).abs() < 0.05
                && (copy.clip_bottom - bottom).abs() < 0.05,
            "{what}: {copy:?}"
        );
    };
    near(&m92, -2.0, 1.0, 12.0, 58.0, "92%");

    let m94 = at(0.94).mint.expect("94%: мятная копия видна");
    near(&m94, 2.0, -1.0, 62.0, 10.0, "94%");

    let s93 = at(0.93).sky.expect("93%: голубая копия видна");
    assert!((s93.opacity - 0.75).abs() < 0.01, "opacity {s93:?}");
    near(&s93, 2.0, -1.0, 40.0, 30.0, "93%");

    let s95 = at(0.95).sky.expect("95%: голубая копия видна");
    near(&s95, -2.0, 1.0, 8.0, 70.0, "95%");

    let hover = uwuwu_ui::theme::glitch_phase(1.0, true);
    assert!(
        (hover.mint.expect("hover: мятная видна").opacity - 0.75).abs() < 0.01,
        "hover мятной opacity 0.75: {hover:?}"
    );
    assert!(
        (hover.sky.expect("hover: голубая видна").opacity - 0.75).abs() < 0.01,
        "hover голубой opacity 0.75: {hover:?}"
    );
}

/// S3 доска: таблица карточки — без двоеточий и разделителя,
/// значения по правому краю (justify-between эталона).
#[test]
fn board_card_property_table_has_no_colons_and_right_aligned_values() {
    let mut ui = UiTest::new(egui::vec2(1200.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board-narrow-long-titles"));
    ui.settle();
    assert!(
        !ui.has_label_contains("Приоритет:"),
        "двоеточия в подписи таблицы эталон не имеет"
    );
    assert!(
        !ui.has_label_contains("Сложность:"),
        "двоеточия в подписи таблицы эталон не имеет"
    );
    let label = first_rect(&ui, "Приоритет");
    let value = first_rect(&ui, "средний");
    assert!(
        value.left() > label.left() + 40.0,
        "значение свойства — по правому краю: метка {label:?}, значение {value:?}"
    );
}

/// S3 доска: заголовок колонки «Требует внимания» — одной строкой
/// и на узкой ширине (board-narrow-long-titles).
#[test]
fn danger_column_title_stays_on_one_line() {
    let mut ui = UiTest::new(egui::vec2(1200.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board-narrow-long-titles"));
    ui.settle();
    let rect = ui.rect_contains("Требует внимания");
    assert!(
        rect.height() < 24.0,
        "заголовок колонки не переносится: высота {rect:?}"
    );
}

/// S4: действия карточки справа в эталонном порядке слева направо:
/// «В работу» | «Закрыть» | «Удалить» (не инверсия right_to_left).
#[test]
fn card_header_actions_left_to_right_etalon_order() {
    let mut ui = UiTest::new(egui::vec2(2560.0, 1440.0));
    ui.seed(|app| seed_for_screen(app, "board-card-wide"));
    ui.settle();
    let work = ui.rect_label("В работу").center().x;
    let close = ui.rect_label("Закрыть").center().x;
    let delete = ui.rect_label("Удалить").center().x;
    assert!(
        work < close && close < delete,
        "порядок действий: В работу@{work} < Закрыть@{close} < Удалить@{delete}"
    );
}

/// S4 параметры: PR — формат `uwuwu-agent#567` эталона, без «PR #N ·»;
/// шапка панели без тега «ЗАДАЧА-N» справа.
#[test]
fn card_params_pr_format_and_no_task_tag() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "card-long-key"));
    ui.settle();
    assert!(
        ui.has_label_contains("uwuwu-agent#755"),
        "PR в формате эталона «uwuwu-agent#755»"
    );
    assert!(
        !ui.has_label_contains("PR #755"),
        "прежний формат «PR #755 · owner/repo» эталоном не предусмотрен"
    );
    assert!(
        !ui.has_label_contains("ЗАДАЧА-"),
        "тега ЗАДАЧА-N в шапке параметров эталон не имеет"
    );
}

/// S4 секции: «ИТОГ»/«ПОСТАНОВКА» капсом без ромбиков и с кнопкой
/// «Вложение» в шапке каждого блока.
#[test]
fn card_sections_caps_with_attach_button() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "card"));
    ui.settle();
    assert!(ui.has_label_contains("ИТОГ"), "секция ИТОГ капсом");
    assert!(
        ui.has_label_contains("ПОСТАНОВКА"),
        "секция ПОСТАНОВКА капсом"
    );
    assert!(
        ui.has_label_contains("Вложение"),
        "кнопка «Вложение» в шапке блока (×2)"
    );
}

/// S6 расписание: чип показывает сырое cron-выражение, не русскую
/// подпись; строки «Агент:» в карточке нет.
#[test]
fn schedule_chip_shows_raw_cron_expression() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "schedule"));
    ui.settle();
    assert!(
        ui.has_label_contains("daily 03:00"),
        "чип — сырое cron-выражение"
    );
    // Человеческая подпись — соседним текстом в скобках, как в
    // эталоне schedule_mobile («(Каждые 15 мин)» у чипа), не чипом.
    assert!(
        ui.has_label_contains("(Каждый день 03:00)"),
        "подпись в скобках рядом с чипом — как в эталоне"
    );
    assert!(
        !ui.has_label("Каждый день 03:00"),
        "чип не подменён русской подписью"
    );
    assert!(
        !ui.has_label_contains("Агент:"),
        "строки «Агент:» в карточке эталона нет"
    );
}

/// S6 цели: статус с иконкой ✦ и подписью карточки эталона
/// («В работе» для open; домен бинарный — «Запланирована» нет).
#[test]
fn goal_status_icon_and_etalon_label() {
    let mut ui = UiTest::new(egui::vec2(390.0, 884.0));
    ui.seed(|app| seed_for_screen(app, "goals"));
    ui.settle();
    // Иконка статуса — пейтер (глифа ✦ в шрифтах нет, тофу на снимке):
    // пинится визуально снимком goals-mobile; здесь — подписи эталона.
    assert!(
        !ui.has_label_contains("Активна"),
        "прежняя подпись «Активна» эталоном карточки не подтверждена"
    );
    assert!(
        ui.has_label_contains("В работе"),
        "подпись open по эталону карточки"
    );
    assert!(ui.has_label_contains("Достигнута"), "подпись closed");
}

/// S7 docs-mobile: иконки действий над путём — редактирование
/// левее удаления (эталонный порядок, не инверсия right_to_left).
#[test]
fn docs_mobile_icon_order_edit_before_delete() {
    let mut ui = UiTest::new(egui::vec2(390.0, 844.0));
    ui.seed(|app| seed_for_screen(app, "docs-read"));
    ui.settle();
    let edit = ui.rect_label("Редактировать документ").center().x;
    let del = ui.rect_label("Удалить документ").center().x;
    assert!(edit < del, "✎ левее 🗑: edit@{edit} delete@{del}");
}

/// S8 devices-mobile: иконки — редактирование левее отключения.
#[test]
fn devices_mobile_icon_order_edit_before_disconnect() {
    let mut ui = UiTest::new(egui::vec2(390.0, 884.0));
    ui.seed(|app| seed_for_screen(app, "devices"));
    ui.settle();
    let edit = first_rect(&ui, "Редактировать устройство:").center().x;
    let del = first_rect(&ui, "Отключить устройство:").center().x;
    assert!(edit < del, "✎ левее 🗑 на мобильном: edit@{edit} del@{del}");
}

/// S2: порядок кнопок строк списков (цели/расписание) — ✎ левее 🗑
/// и на десктопе (хелпер icon_actions, не ручной RTL).
#[test]
fn row_icons_edit_left_of_delete_on_desktop() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "schedule"));
    ui.settle();
    let edit = first_rect(&ui, "Редактировать расписание:").center().x;
    let del = first_rect(&ui, "Удалить расписание:").center().x;
    assert!(edit < del, "✎ левее 🗑: edit@{edit} del@{del}");
}

/// S2-ревью (Common 5): ряд OAuth — пауза | ✎ | 🗑 слева направо
/// по построению (фиксированная аллокация хелпера), с геометрическим пином.
#[test]
fn oauth_row_actions_left_to_right_pause_edit_delete() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "connections"));
    ui.settle();
    let pause = first_rect(&ui, "Приостановить OAuth клиент:").center().x;
    let edit = first_rect(&ui, "Редактировать OAuth клиент:").center().x;
    let delete = first_rect(&ui, "Удалить OAuth клиент:").center().x;
    assert!(
        pause < edit && edit < delete,
        "порядок ряда OAuth: пауза@{pause} < ✎@{edit} < 🗑@{delete}"
    );
}

/// S1-ревью (Common 2): подписи мобильного топбара одной строкой —
/// «Документация» не переносится посреди слова ни на 390, ни на 300.
#[test]
fn mobile_topbar_tab_labels_stay_one_line() {
    for width in [390.0, 300.0] {
        let mut ui = UiTest::new(egui::vec2(width, 900.0));
        ui.seed(|app| seed_for_screen(app, "board"));
        ui.settle();
        let rect = first_rect(&ui, "Документация");
        // Высота узла кнопки — interact_size 34 в одну строку;
        // перенос подписи давал ≥38 (две строки текста).
        assert!(
            rect.height() <= 35.0,
            "ширина {width}: подпись вкладки в одну строку, высота {:?}",
            rect.height()
        );
    }
}

/// Low 2 ревью-раунда фикса (#2531): карточки режима новой задачи —
/// одна выровненная строка равных третей эталона create_task_modal:
/// вершины labels совпадают, шаги левых краёв равны (ячейки грида).
#[test]
fn mode_cards_one_aligned_row_of_equal_thirds() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "new-task"));
    ui.settle();
    // #2654 S3: параметры свёрнуты аккордеоном эталона — карточки
    // режима живут под «ПАРАМЕТРЫ», сначала раскрываем аккордеон.
    ui.click_label_contains("ПАРАМЕТРЫ");
    ui.settle();
    let normal = ui.rect_label("Обычная задача");
    let direct = ui.rect_label("Прямая задача (сразу в работе)");
    let draft = ui.rect_label("Черновик (вне пайплайна до подъёма владельцем)");
    let tops = [normal.top(), direct.top(), draft.top()];
    let spread = tops.iter().copied().fold(f32::MIN, f32::max)
        - tops.iter().copied().fold(f32::MAX, f32::min);
    assert!(
        spread <= 3.0,
        "карточки режима одной строкой: вершины {tops:?}"
    );
    let step1 = direct.left() - normal.left();
    let step2 = draft.left() - direct.left();
    assert!(
        (step1 - step2).abs() <= 4.0,
        "трети равны: шаги {step1:.1} и {step2:.1}"
    );
}

/// Low 1 ревью-раунда фикса (#2531): на 300px вкладка «Документация»
/// видна полностью — узел не уже полной подписи (усечённая подпись
/// «Документац…» была на снимке board-300 до фикса).
#[test]
fn mobile_topbar_documentation_full_width_at_300() {
    let mut ui = UiTest::new(egui::vec2(300.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board"));
    ui.settle();
    let rect = first_rect(&ui, "Документация");
    // Единый кегль ряда на 300px — 10 (Low раунда 3): полная подпись
    // ≈70px; усечённая эллипсисом была 56.1 (проба тестера на до-фиксе).
    assert!(
        rect.width() >= 63.0,
        "полная подпись на 300px: ширина {:?}",
        rect.width()
    );
}

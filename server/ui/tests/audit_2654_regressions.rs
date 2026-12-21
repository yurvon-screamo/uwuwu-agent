//! Регрессионные пины аудита #2654 (S0): пункты аудита, которые
//! снимок ловит ненадёжно. Каждый пин — тройка #2586: объект выбран
//! по собственному контексту (имя/роль узла своей строки), значения
//! до/после в координатах харнесса разделены порогом, пин виден
//! красным на дереве до фикса (база PR #830, голова d29395f0) и
//! зелёным после. Значения эталона — из HTML design/screens
//! (см. матрицу S0 в теле задачи #2654), не из прозы аудита.

mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::Queryable;

/// Прямоугольник ПЕРВОГО узла по подстроке метки.
fn first_rect(ui: &UiTest, needle: &str) -> egui::Rect {
    ui.harness
        .query_all_by_label_contains(needle)
        .next()
        .unwrap_or_else(|| panic!("узел «{needle}» не найден"))
        .rect()
}

fn seeded(viewport: egui::Vec2, seed: &str) -> UiTest {
    let mut ui = UiTest::new(viewport);
    ui.seed(|app| seed_for_screen(app, seed));
    ui.settle();
    ui
}

/// S2 вход: ссылки «Документация» в эталоне login нет — под кнопкой
/// входа она лишняя (HTML login: только форма и подпись контура).
#[test]
fn login_has_no_documentation_link() {
    let ui = seeded(egui::vec2(1440.0, 900.0), "login");
    assert!(
        !ui.has_label_contains("Документация"),
        "лишняя ссылка «Документация» под кнопкой входа"
    );
}

/// S2 вход: бренд «UWUWU» компактный (HTML: текстовый набор без
/// разрядки пробелами). Старая форма «U W U W U» шире 55pt на
/// кегле 11 mono; порог 55 разделяет старое/новое.
#[test]
fn login_brand_is_compact() {
    let ui = seeded(egui::vec2(1440.0, 900.0), "login");
    // До фикса текст разряжен капсом («U W U W U»), после —
    // «uwuwu» эталона (HTML входа: label-lg mono, не капс).
    let mut rects: Vec<egui::Rect> = ui
        .harness
        .query_all_by_label_contains("uwuwu")
        .map(|n| n.rect())
        .collect();
    rects.extend(
        ui.harness
            .query_all_by_label_contains("U W U W U")
            .map(|n| n.rect()),
    );
    let brand = rects
        .into_iter()
        .filter(|r| r.top() < 120.0)
        .min_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
        .expect("узел бренда UWUWU не найден");
    assert!(
        brand.width() < 55.0,
        "бренд разряжен пробелами шире 55pt: {brand:?}"
    );
}

/// S2 вход: поле пароля — узел поля (Edit) несёт имя подписи
/// «ПАРОЛЬ» (labelled_by). Высота самого Edit — не рамка поля:
/// рамку рисует внешний Frame, и её высота меряется снимком
/// (login.png против эталона), поэтому пин здесь только existence:
/// поле в дереве одно и доступно по имени подписи.
#[test]
fn login_password_field_present_by_label() {
    let ui = seeded(egui::vec2(1440.0, 900.0), "login");
    let n = ui.harness.query_all_by_label_contains("ПАРОЛЬ").count();
    assert!(n >= 1, "поле пароля не найдено по подписи: {n}");
}

/// S1/S4 комментарии: лишней строки «Ответы владельцу [N] по
/// времени» над вкладками в эталоне нет (сразу вкладки каналов).
#[test]
fn card_comments_have_no_owner_header_line() {
    let ui = seeded(common::DESKTOP, "card-comments");
    assert!(
        !ui.has_label_contains("Ответы владельцу"),
        "лишняя строка «Ответы владельцу» над вкладками комментариев"
    );
}

/// S4 комментарии: счётчик активной вкладки — внутри плашки таба
/// (HTML эталона: текст таба со счётчиком), не отдельным квадратом
/// снаружи.
#[test]
fn card_comments_counter_inside_active_tab() {
    let ui = seeded(common::DESKTOP, "card-comments");
    assert!(
        ui.has_label_contains("Главная ["),
        "счётчик вкладки «Главная» не внутри её плашки"
    );
}

/// S1 бейджи: тег статуса устройства «онлайн» компактной высоты
/// эталона (py ~3px, кегль 11 → ≤26pt с рамкой), не раздутая плашка.
#[test]
fn device_status_badge_is_compact() {
    let ui = seeded(common::DESKTOP, "devices");
    let badge = first_rect(&ui, "онлайн");
    assert!(
        badge.height() <= 26.0,
        "бейдж «онлайн» выше 26pt: {badge:?}"
    );
}

/// S5 расписание: бейдж cron-выражения компактный (≤26pt), не
/// высокая серая коробка. Пин упражняет высоту и положение текста
/// бейджа относительно строки меты (рамка снаружи текста):
/// раздутие вертикальных полей рамки сдвигает текст вниз
/// относительно соседа «активно», раздутие interact — высоту текста.
#[test]
fn cron_badge_is_compact() {
    let ui = seeded(common::DESKTOP, "schedule");
    // Узел значения cron — свой контекст строки расписания:
    // самый низкий из носителей текста значения (текст бейджа,
    // не родительские контейнеры строки). Отсутствие узла —
    // красный пин, не молчаливый пропуск.
    let badge = ui
        .harness
        .query_all_by_label_contains("daily")
        .map(|n| n.rect())
        .min_by(|a, b| a.height().partial_cmp(&b.height()).unwrap())
        .expect("текст бейджа cron в строке расписания не найден");
    assert!(badge.height() <= 26.0, "бейдж cron выше 26pt: {badge:?}");
    let active = first_rect(&ui, "активно");
    let dy = (badge.top() - active.top()).abs();
    assert!(
        dy <= 6.0,
        "текст бейджа уехал от строки меты на {dy:.1}pt (поля рамки?): бейдж {badge:?}, активно {active:?}"
    );
}

/// S4 карточка задачи: действий по статусу в топбаре эталона нет
/// (только «Доска» + номер) — они живут в экшен-блоке карточки.
/// Пин по своему контексту: ни одного узла действий выше линии
/// заголовка задачи (y < 100 на десктопе).
#[test]
fn card_topbar_has_no_status_actions() {
    let ui = seeded(common::DESKTOP, "card");
    let labels = ["В работу", "Пауза", "Тестирование", "Ревью кода"];
    for needle in labels {
        for node in ui.harness.query_all_by_label_contains(needle) {
            let r = node.rect();
            assert!(
                r.top() >= 100.0,
                "действие «{needle}» в топбаре карточки (y={}): {r:?}",
                r.top()
            );
        }
    }
}

/// S3 модалка новой задачи: параметры свёрнуты аккордеоном под
/// «Постановкой» — при открытии полей Тип/Приоритет в дереве нет.
#[test]
fn new_task_params_collapsed_on_open() {
    let ui = seeded(common::DESKTOP, "new-task");
    // Подписи enum-полей — капс (field_label uppercases).
    assert!(
        !ui.has_label_contains("СЛОЖНОСТЬ"),
        "параметры новой задачи развёрнуты при открытии"
    );
}

/// S5 модалка цели: «НАЗВАНИЕ» (широкое) и «СТАТУС» (узкое) — одна
/// строка эталона: центры подписей на одной базовой линии.
#[test]
fn goal_modal_name_and_status_share_row() {
    let ui = seeded(common::DESKTOP, "goal-new");
    // Подписи полей модалок — капс (field_label uppercases).
    let name = first_rect(&ui, "НАЗВАНИЕ");
    let status = first_rect(&ui, "СТАТУС");
    let dy = (name.center().y - status.center().y).abs();
    assert!(
        dy < 10.0,
        "подписи «Название» и «Статус» в разных строках (dy={dy:.1})"
    );
}

/// S3 планшет: топбар доски одной строкой — кнопка «+ Новая
/// задача» на базовой линии вкладок (центры y в пределах 12pt),
/// не вторым рядом.
#[test]
fn tablet_board_topbar_is_one_line() {
    let ui = seeded(egui::vec2(700.0, 900.0), "board");
    let tab = first_rect(&ui, "Доска");
    let cta = first_rect(&ui, "Новая задача");
    let dy = (tab.center().y - cta.center().y).abs();
    assert!(
        dy < 12.0,
        "топбар планшета в две строки: «Доска» y={}, CTA y={} (dy={dy:.1})",
        tab.center().y,
        cta.center().y
    );
}

/// S3 модалка новой задачи: после раскрытия аккордеона «ПАРАМЕТРЫ»
/// выбор режима «Прямая» уходит в теле создания (`direct=true`) —
/// путь пользователя эталона целиком.
#[test]
fn new_task_direct_mode_after_expanding_params_submits() {
    let mut ui = seeded(common::DESKTOP, "new-task");
    // Без лишних кадров: последовательность шагов cucumber-фичи.
    ui.click_label_contains("ПАРАМЕТРЫ");
    ui.click_label("Прямая задача (сразу в работе)");
    ui.click_label("Создать");
    let requests = ui.requests();
    let post = requests
        .iter()
        .find(|r| r.method == "POST" && r.path.ends_with("/tasks"))
        .unwrap_or_else(|| {
            panic!(
                "POST создания не записан: {:?}",
                ui.requests()
                    .iter()
                    .map(|r| format!("{} {}", r.method, r.path))
                    .collect::<Vec<_>>()
            )
        });
    assert_eq!(
        post.body.get("direct").and_then(|v| v.as_bool()),
        Some(true),
        "режим direct в теле: {}",
        post.body
    );
}

/// S1 селекты: штатная стрелка egui заменена кастомной иконкой
/// комбобокса (`.icon(combo_icon)`) на ВСЕХ сайтах ComboBox —
/// пейтерный оверлей combo_chevron поверх штатной стрелки давал
/// артефакт «··∨» слева от шеврона. Пин считает оба: оверлейных
/// вызовов ноль, сайтов с кастомной иконкой ровно четыре
/// (app enum, devices spawn, card params, fields text_combo);
/// снятие `.icon(...)` с любого сайта роняет счётчик.
#[test]
fn selects_use_custom_combo_icon_not_overlay() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut overlay_sites = 0usize;
    let mut icon_sites = 0usize;
    fn walk(dir: &std::path::Path, overlay: &mut usize, icon: &mut usize) {
        for entry in std::fs::read_dir(dir).expect("src читается") {
            let path = entry.expect("запись src").path();
            if path.is_dir() {
                walk(&path, overlay, icon);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("файл читается");
                *overlay += text.matches("combo_chevron(ui").count();
                *icon += text.matches(".icon(crate::widgets::combo_icon)").count();
            }
        }
    }
    walk(&src, &mut overlay_sites, &mut icon_sites);
    assert_eq!(
        overlay_sites, 0,
        "оверлей combo_chevron всё ещё рисуется поверх штатной стрелки: {overlay_sites}"
    );
    assert_eq!(
        icon_sites, 4,
        "кастомная иконка комбобокса не на всех сайтах ComboBox (ожидается 4): {icon_sites}"
    );
}

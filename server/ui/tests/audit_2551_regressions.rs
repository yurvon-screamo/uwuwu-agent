//! Регрессионные пины свежего аудита UI (#2551): классы, которые
//! снимок ловит ненадёжно, — свечение primary по состояниям, форма
//! скрепки, базовая линия мобильных вкладок, ширина мобильных
//! карточек секретов, отсутствие дублей кнопок пустых состояний,
//! иконки действий у правого края (расписание, вики).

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

/// S1 (#2937): полосы ореола смежны точно — внутренний край
/// очередной полосы равен внешнему краю предыдущей, без зазоров
/// и перекрытий; альфа строго убывает наружу. Предикат считает
/// полосы как Inside-обводки: полоса (expand,width) занимает
/// [expand-width, expand] от края прямоугольника.
fn bands_tiled(bands: &[(f32, f32, u8)]) -> bool {
    let mut sorted: Vec<(f32, f32)> = bands.iter().map(|&(e, w, _)| (e, w)).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    sorted.first().is_some_and(|&(e, w)| (e - w).abs() < 0.01)
        && sorted
            .windows(2)
            .all(|w| (w[1].0 - w[1].1 - w[0].0).abs() < 0.01)
}

/// S1: свечение primary только на hover (тень HTML-эталона
/// `0 0 20px rgba(143,209,181,0.28)`); в покое ореола нет —
/// статичные пары PNG именно это и ловят. Геометрия — общая
/// таблица `halo_bands`: покой (пик 0) пуст, hover-полосы смежны
/// и монотонны; прежние параметры перекрывались и предикат их
/// отвергает (негативный контроль на старых числах).
#[test]
fn primary_glow_only_on_hover() {
    let rest = uwuwu_ui::widgets::halo_bands(0);
    assert!(
        rest.iter().all(|&(_, _, a)| a == 0),
        "покой без ореола: {rest:?}"
    );
    let hover = uwuwu_ui::widgets::halo_bands(71);
    assert!(
        hover.iter().all(|&(_, _, a)| a > 0),
        "hover-тень эталона на месте: {hover:?}"
    );
    assert!(bands_tiled(&hover), "полосы ореола смежны точно: {hover:?}");
    assert!(
        hover.windows(2).all(|w| w[0].2 > w[1].2),
        "альфа строго убывает наружу: {hover:?}"
    );
    // Негативный контроль: прежняя пара (expand 6/ширина 10 и
    // expand 2/ширина 5) занимала -4..+6 и -3..+2 — перекрытие,
    // а не зазор; такой набор предикат обязан отвергнуть.
    let legacy = [(6.0_f32, 10.0_f32, 16_u8), (2.0, 5.0, 30)];
    assert!(
        !bands_tiled(&legacy),
        "прежние перекрывающиеся полосы не смежны: {legacy:?}"
    );
}

/// S1: скрепка — ломаная в духе lucide-paperclip эталона, а не
/// круг с хвостом (глиф «Марс» прежней версии).
#[test]
fn paperclip_is_not_mars_glyph() {
    let pts = uwuwu_ui::icons::paperclip_points();
    let min_x = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let max_x = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let min_y = pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let max_y = pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_x - min_x > 14.0 && max_y - min_y > 14.0,
        "диагональная вытянутая скрепка, bbox {}x{}",
        max_x - min_x,
        max_y - min_y
    );
    // Старт и конец ломаной — разные концы витков эталона.
    assert!(
        (pts[0].0 - 21.4).abs() < 0.5 && (pts[pts.len() - 1].0 - 15.0).abs() < 0.5,
        "концы paperclip: {:?}…{:?}",
        pts[0],
        pts[pts.len() - 1]
    );
}

/// S2: мобильные вкладки топбара на одной базовой линии
/// (прежняя «лесенка» — аллокация ячеек высотой 0).
#[test]
fn mobile_tabs_share_baseline() {
    let mut ui = UiTest::new(egui::vec2(390.0, 884.0));
    ui.seed(|app| seed_for_screen(app, "board-mobile"));
    ui.settle();
    let ys: Vec<f32> = ["Доска", "Цели", "Расписание", "Документация", "Секреты"]
        .iter()
        .map(|name| first_rect(&ui, name).center().y)
        .collect();
    let spread = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max)
        - ys.iter().cloned().fold(f32::INFINITY, f32::min);
    assert!(spread < 6.0, "вкладки лесенкой, разброс центров y: {ys:?}");
}

/// S6: мобильная карточка секрета тянется на всю ширину колонки
/// (прежняя форма сжималась по контенту до ~60%).
#[test]
fn secret_mobile_card_full_width() {
    let mut ui = UiTest::new(egui::vec2(390.0, 884.0));
    ui.seed(|app| {
        app.debug_seed_secrets(vec![
            uwuwu_ui::api::SecretRow {
                key: "OPENAI_API_KEY".into(),
                description: Some("Ключ OpenAI".into()),
            },
            uwuwu_ui::api::SecretRow {
                key: "SENTRY_AUTH_TOKEN".into(),
                description: Some("Токен Sentry для стенда".into()),
            },
        ]);
    });
    ui.settle();
    let name = first_rect(&ui, "OPENAI_API_KEY");
    assert!(
        name.right() > 320.0,
        "имя у правого края широкой карточки (viewport 390): {name:?}"
    );
    // Копирование доступно и у скрытого секрета (эталон).
    assert!(
        ui.has_label_contains("Копировать секрет: OPENAI_API_KEY"),
        "кнопка копирования у скрытого секрета"
    );
}

/// S6: пустые состояния без дубля кнопки «подключить/создать» —
/// в шапке её нет, одна внутри пустой карточки.
#[test]
fn empty_states_have_single_create_button() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "devices-empty"));
    ui.settle();
    let n = ui
        .harness
        .query_all_by_label("Подключить устройство")
        .count();
    assert_eq!(n, 1, "кнопка подключения одна: {n}");

    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "connections-empty"));
    ui.settle();
    let n = ui.harness.query_all_by_label("＋ OAuth клиент").count();
    assert_eq!(n, 1, "кнопка нового OAuth-клиента одна: {n}");
}

/// S5: иконки действий карточки расписания у правого края
/// (прежняя аллокация заголовка схлопывалась следом за текстом).
#[test]
fn schedule_row_icons_at_right_edge() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "schedule"));
    ui.settle();
    let edit = first_rect(&ui, "Редактировать расписание:");
    assert!(
        edit.center().x > 1000.0,
        "карандаш у правого края карточки: {edit:?}"
    );
}

/// S7: иконки правки/удаления статьи вики прижаты вправо и при
/// наличии даты (прежде липли к дате из-за той же аллокации).
#[test]
fn wiki_article_icons_at_right_edge() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "docs-read"));
    ui.settle();
    let edit = first_rect(&ui, "Редактировать документ");
    assert!(
        edit.center().x > 1000.0,
        "карандаш статьи у правого края: {edit:?}"
    );
}

/// S3: на планшетной ширине 700px карточки доски не уезжают за
/// правый край вьюпорта и не налезают на соседнюю колонку
/// (значение «средний» в карточке «Требует внимания» — репро аудита).
/// Порог по ТЕКСТУ значения — 676, а не запасные 6px от края: рамка
/// карточки продолжается вправо на внутренний паддинг (~12px), и
/// снимок board-tablet на HEAD #796 показывал обрезанную рамку с
/// текстом «средни»/«ФИЧ» у края холста при текстовых rect до 691 —
/// эталон держит правый край текста карточки второй колонки около
/// 660 при ширине 700.
#[test]
fn tablet_board_cards_fit_viewport() {
    let mut ui = UiTest::new(egui::vec2(700.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board"));
    ui.settle();
    let mut checked = 0usize;
    for node in ui.harness.query_all_by_label_contains("средний") {
        checked += 1;
        let r = node.rect();
        assert!(
            r.right() <= 676.0,
            "значение у правого края вьюпорта 700 — рамка карточки за холстом: {r:?}"
        );
    }
    assert!(
        checked >= 5,
        "пин вакуумен: узлов «средний» всего {checked}"
    );
}

/// S3: шаг строк Приоритет/Сложность карточки доски — плотный ритм
/// эталона boards (pitch ~15px), не раздутый интервал стека egui.
#[test]
fn board_card_meta_rows_tight_pitch() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board-detail"));
    ui.settle();
    let prio = first_rect(&ui, "Приоритет");
    let cx = first_rect(&ui, "Сложность");
    let pitch = cx.top() - prio.top();
    assert!(
        pitch < 20.0,
        "шаг строк меты {pitch:.1}px против эталонных ~15px"
    );
}

/// Копирование скрытого секрета одним кликом (#2551-ревью раунд 2):
/// клик «Копировать» шлёт ровно один reveal, по приходу значения
/// оно показано без второго клика (copy_text срабатывает в
/// on_secret_revealed по флагу copy_after_reveal), повторный клик
/// копирует напрямую без нового reveal.
#[test]
fn secret_copy_when_hidden_reveals_once() {
    use common::{secret_rows, DESKTOP};
    use uwuwu_ui::api::Msg;
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_board(vec![]));
    ui.settle();
    ui.click_label("Секреты");
    ui.inject(Msg::Secrets(secret_rows()));
    ui.settle();
    ui.click_label("Копировать секрет: SENTRY_AUTH_TOKEN");
    let reveal_count = |ui: &UiTest| {
        ui.request_paths()
            .iter()
            .filter(|p| p.ends_with("/reveal"))
            .count()
    };
    assert_eq!(
        reveal_count(&ui),
        1,
        "один reveal по клику копии: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::SecretRevealed {
        project: "uwuwu".into(),
        key: "SENTRY_AUTH_TOKEN".into(),
        value: Ok("sentryvalue2507".into()),
    });
    // Один кадр: poll обрабатывает ответ и копирует в буфер именно
    // в этом кадре (команда CopyText последнего FullOutput).
    ui.harness.run();
    let copied: Vec<String> = ui
        .harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        copied,
        vec!["sentryvalue2507".to_string()],
        "значение в буфере обмена сразу по приходу reveal, без второго клика"
    );
    ui.settle();
    assert!(
        ui.has_label_contains("sentryvalue"),
        "значение показано по приходу ответа без второго клика"
    );
    assert!(
        ui.has_label_contains("Скрыть секрет: SENTRY_AUTH_TOKEN"),
        "действие стало «Скрыть»"
    );
    ui.click_label("Копировать секрет: SENTRY_AUTH_TOKEN");
    assert_eq!(
        reveal_count(&ui),
        1,
        "второй клик копирует напрямую, без нового reveal: {:?}",
        ui.request_paths()
    );
}

/// Карточки режима постановки — высота эталона ~38px: замер одной
/// строки и рендер с truncate согласованы, глобальная высота
/// контролов (34) ряд не раздувает.
#[test]
fn mode_cards_match_etalon_height() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "new-task"));
    ui.settle();
    // #2654 S3: карточки режима под свёрнутым аккордеоном «ПАРАМЕТРЫ».
    ui.click_label_contains("ПАРАМЕТРЫ");
    ui.settle();
    for needle in [
        "Обычная задача",
        "Прямая задача",
        "вне пайплайна до подъёма",
    ] {
        let r = first_rect(&ui, needle);
        assert!(
            r.height() <= 42.0,
            "карточка {needle} выше эталонных ~38px: {r:?}"
        );
    }
}

/// S3: шапка опасной колонки на планшете целиком во вьюпорте 700 —
/// счётчик и заголовок не срезаны правым краем холста (тот же класс
/// ширины, что у карточек: ширина шапки — от переданной ширины
/// колонки, не от замера внутри фрейма).
#[test]
fn tablet_danger_header_fits_viewport() {
    let mut ui = UiTest::new(egui::vec2(700.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board"));
    ui.settle();
    let title = first_rect(&ui, "Требует внимания");
    assert!(
        title.right() <= 690.0,
        "заголовок опасной колонки за правым краем 700: {title:?}"
    );
    // Счётчик ИМЕННО опасной колонки: тот же y-диапазон, что у её
    // заголовка (фильтр по верху экрана ловил счётчик «Аналитики»).
    // Порог 676 разделяет до/после фикса: обрезанный счётчик
    // заканчивался на 685, исправленный — на 669.
    let counts: Vec<egui::Rect> = ui
        .harness
        .query_all_by_label("1")
        .map(|n| n.rect())
        .filter(|r| {
            r.center().y > title.top() - 4.0
                && r.center().y < title.bottom() + 4.0
                && r.left() > title.left()
        })
        .collect();
    assert!(
        !counts.is_empty(),
        "счётчик опасной колонки рядом с её заголовком не найден"
    );
    for r in &counts {
        assert!(
            r.right() <= 676.0,
            "счётчик опасной колонки обрезан краем 700: {r:?}"
        );
    }
}

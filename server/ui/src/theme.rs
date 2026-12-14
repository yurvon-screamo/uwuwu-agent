//! Токены «uwuwu Precision Dark» (DESIGN.md v2.4.0) в тему egui.
//! Шрифты — Geist + JetBrains Mono по DESIGN.md (#2443, файлы и
//! лицензии — FONTS.md); фоновую атмосферу рисует `backdrop` (только
//! орбы: scanlines/dot-grid DESIGN.md запрещает).

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x0e);
pub const SURFACE_LOW: Color32 = Color32::from_rgb(0x11, 0x14, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x1a, 0x1d);
pub const SURFACE_HIGH: Color32 = Color32::from_rgb(0x1e, 0x23, 0x27);
pub const SURFACE_HIGHEST: Color32 = Color32::from_rgb(0x26, 0x2c, 0x31);
pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x2b, 0x30);
/// Заливка полей ввода макета: почти чёрная, темнее панелей (secondary container).
pub const FIELD_BG: Color32 = Color32::from_rgb(0x0d, 0x10, 0x13);
pub const TEXT: Color32 = Color32::from_rgb(0xed, 0xf0, 0xf3);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9c, 0xa5, 0xaf);
pub const MINT: Color32 = Color32::from_rgb(0x8f, 0xd1, 0xb5);
pub const ON_MINT: Color32 = Color32::from_rgb(0x08, 0x24, 0x19);
pub const SKY: Color32 = Color32::from_rgb(0x7e, 0xb6, 0xf7);
pub const LAVENDER: Color32 = Color32::from_rgb(0xc4, 0xa5, 0xf5);
pub const ERROR: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
/// Янтарь баннера секрета OAuth-клиента (S11 #2508, amber-500 макета).
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);
pub const SUCCESS: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);

/// Тот же цвет с заданной альфой (полупрозрачные слои макета).
pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Радиусы макета (DESIGN.md v2.4.0): теги и поля — 3px, контейнеры
/// и кнопки — 4px, модалки — 6px. `rounded-full` разрешён только
/// орбам фона и точкам-индикаторам; пилюли — прямоугольные теги.
pub const RADIUS_TAG: u8 = 3;
pub const RADIUS_CONTAINER: u8 = 4;
pub const RADIUS_MODAL: u8 = 6;

/// Пилюля макета: тёмный тонированный фон + рамка в цвет акцента,
/// текст тем же акцентом; форма — прямоугольный тег 3px.
#[derive(Clone, Copy)]
pub struct Pill {
    pub fg: Color32,
    pub bg: Color32,
    pub border: Color32,
}

pub fn pill(fg: Color32) -> Pill {
    Pill {
        fg,
        bg: alpha(fg, 26),
        border: alpha(fg, 150),
    }
}

/// Пилюля нейтрального ауры (сложность, счётчики): серый текст/рамка.
pub fn pill_dim() -> Pill {
    Pill {
        fg: TEXT_DIM,
        bg: alpha(SURFACE_HIGHEST, 120),
        border: alpha(BORDER, 255),
    }
}

/// Подписи пилюль и селектов — одни слова (#2443 ревью C2): короткие
/// формы доски с заглавной буквы; те же строки живут в
/// KIND_OPTIONS/PRIORITY_OPTIONS/COMPLEXITY_OPTIONS (app.rs), пин —
/// тест options_match_pill_labels в app.rs.
pub fn priority_pill(priority: &str) -> (&'static str, Pill) {
    match priority {
        "high" => ("Высокий", pill(ERROR)),
        "low" => ("Низкий", pill(SKY)),
        _ => ("Средний", pill_dim()),
    }
}

pub fn kind_pill(kind: &str) -> (String, Pill) {
    let (label, p): (&str, Pill) = match kind {
        "feature" => ("Фича", pill(MINT)),
        "bug" => ("Баг", pill(ERROR)),
        "infrastructure" => ("Инфра", pill(LAVENDER)),
        "docs" => ("Док", pill(SKY)),
        "refactoring" => ("Рефакторинг", pill(LAVENDER)),
        "spike" => ("Спайк", pill(SKY)),
        "qa" => ("Тесты", pill(MINT)),
        _ => ("Прочее", pill_dim()),
    };
    (label.to_string(), p)
}

pub fn complexity_pill(c: &str) -> (&'static str, Pill) {
    match c {
        "high" => ("Сложная", pill_dim()),
        "low" => ("Простая", pill_dim()),
        _ => ("Обычная", pill_dim()),
    }
}

/// Акцент статуса для пилюли/строки «Статус» в параметрах карточки.
pub fn status_accent(status: &str) -> Color32 {
    match status {
        "Needs attention" => ERROR,
        "Done" | "Review" => MINT,
        "In Progress" | "Testing" | "Testing review" | "Result review" => SKY,
        "Design" | "Plan review" => LAVENDER,
        _ => TEXT_DIM,
    }
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Geist".into(),
        FontData::from_static(include_bytes!("../Geist.ttf")).into(),
    );
    fonts.font_data.insert(
        "JetBrainsMono".into(),
        FontData::from_static(include_bytes!("../JetBrainsMono.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Geist".into());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "JetBrainsMono".into());
    ctx.set_fonts(fonts);

    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = alpha(SURFACE, 250);
    v.faint_bg_color = SURFACE_LOW;
    // Поля ввода макета — почти чёрные с волосной рамкой, не светло-серые.
    // text_edit_bg_color задаём явно: TextEdit красится именно им.
    v.extreme_bg_color = FIELD_BG;
    v.text_edit_bg_color = Some(FIELD_BG);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = MINT;
    // Фокус поля: рамка selection.stroke — mint, как hover макета
    // (тёмный ON_MINT на тёмном поле не читался).
    v.selection.stroke = Stroke::new(1.0, MINT);
    v.widgets.noninteractive.bg_fill = alpha(SURFACE_LOW, 215);
    v.widgets.noninteractive.weak_bg_fill = alpha(SURFACE_LOW, 215);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    // Неактивные контролы (комбо, кнопки без своей заливки) — тем же
    // тёмным полем, что и ввод: серые бары egui в макете отсутствуют.
    // Важно: ButtonStyle красит рамку из weak_bg_fill, не bg_fill.
    v.widgets.inactive.bg_fill = alpha(FIELD_BG, 242);
    v.widgets.inactive.weak_bg_fill = alpha(FIELD_BG, 242);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.corner_radius = CornerRadius::same(4);
    v.widgets.hovered.bg_fill = alpha(SURFACE_HIGH, 240);
    v.widgets.hovered.weak_bg_fill = alpha(SURFACE_HIGH, 240);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.hovered.corner_radius = CornerRadius::same(4);
    v.widgets.active.bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.weak_bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.active.corner_radius = CornerRadius::same(4);
    v.widgets.open.bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.weak_bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.open.corner_radius = CornerRadius::same(4);
    v.window_corner_radius = CornerRadius::same(RADIUS_MODAL);
    v.menu_corner_radius = CornerRadius::same(RADIUS_CONTAINER);
    ctx.set_visuals(v);

    // Высота контролов макета (~34pt полей/комбо вместо щели 20pt egui):
    // interact_size.y тянет TextEdit и ComboBox, button_padding — их
    // внутренние поля (у TextEdit inner_margin берётся оттуда же).
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.interact_size.y = 34.0;
        style.spacing.button_padding = egui::vec2(10.0, 7.0);
    });
}

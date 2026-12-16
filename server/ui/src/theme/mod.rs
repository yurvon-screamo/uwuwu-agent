//! Токены «uwuwu Precision Dark» (DESIGN.md v2.4.0) в тему egui.
//! Шрифты — Geist + JetBrains Mono по DESIGN.md (#2443, файлы и
//! лицензии — FONTS.md); фоновую атмосферу рисует `backdrop` (только
//! орбы: scanlines/dot-grid DESIGN.md запрещает).
//!
//! Состав: цвета и [`apply`] здесь, пилюли — [`pill`], глитч-фаза
//! заголовка — [`glitch`], шкала отступов, радиусов и кеглей —
//! [`scale`] (ступени перепроданы отсюда: `theme::SPACE_8`,
//! `theme::RADIUS_TAG`).

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub mod glitch;
pub mod pill;
pub mod scale;

pub use glitch::{glitch_phase, GlitchCopy, GlitchPhase};
pub use pill::{complexity_pill, kind_pill, pill, pill_dim, priority_pill, status_accent, Pill};
pub use scale::{
    inset, inset_all, CONTROL_H, CONTROL_H_LG, RADIUS_CONTAINER, RADIUS_HAIR, RADIUS_MARK,
    RADIUS_MODAL, RADIUS_TAG, SCROLL_BAR_WIDTH, SPACE_1, SPACE_10, SPACE_12, SPACE_14, SPACE_16,
    SPACE_18, SPACE_2, SPACE_24, SPACE_28, SPACE_3, SPACE_32, SPACE_4, SPACE_5, SPACE_6, SPACE_8,
    TEXT_11, TEXT_12, TEXT_13, TEXT_14, TEXT_15, TEXT_16, TEXT_17, TEXT_18, TEXT_19, TEXT_20,
    TEXT_22, TEXT_24, TEXT_28,
};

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
/// Тёмный текст на сплошной красной заливке (on-error эталона).
pub const ON_ERROR: Color32 = Color32::from_rgb(0x2b, 0x09, 0x09);
/// Янтарь баннера секрета OAuth-клиента (S11 #2508, amber-500 макета).
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);
pub const SUCCESS: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);

/// Тот же цвет с заданной альфой (полупрозрачные слои макета).
pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Имя семейства заголовков (Geist SemiBold, #2531 S1): отдельный
/// инстансированный файл веса 600 — epaint 0.37 публичный FontData
/// variation-координат не expose-ит, variable-файл вес задать не даёт.
pub const HEADING_FAMILY: &str = "GeistSemi";

/// Имя семейства medium-текста (Geist Medium, вес 500, #2654 S1):
/// эталонные карточки/модалки — `font-medium`, страницы — semibold.
/// Отдельный инстанс wght=500 из того же variable-файла (прецедент
/// SemiBold выше); FONTS.md дополнен в том же срезе.
pub const MEDIUM_FAMILY: &str = "GeistMedium";

/// Заголовок макета: Geist SemiBold (600 по DESIGN.md) заданного
/// кегля и цвета. Заменяет прежний `.strong()` (он меняет только
/// цвет, вес оставался Regular).
pub fn heading(text: &str, size: f32, color: Color32) -> egui::RichText {
    egui::RichText::new(text)
        .font(egui::FontId::new(
            size,
            FontFamily::Name(HEADING_FAMILY.into()),
        ))
        .color(color)
}

/// Текст веса medium (500) эталона: заголовки модалок и карточек
/// (`font-headline ... font-medium` в HTML экранов, #2654 S1).
pub fn medium(text: &str, size: f32, color: Color32) -> egui::RichText {
    egui::RichText::new(text)
        .font(egui::FontId::new(
            size,
            FontFamily::Name(MEDIUM_FAMILY.into()),
        ))
        .color(color)
}

/// Вертикальная набивка кнопок темы: вне лестницы SPACE_* —
/// поименованная константа роли (правило scale.rs).
const BUTTON_PADDING_Y: f32 = 7.0;

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Geist".into(),
        FontData::from_static(include_bytes!("../../Geist.ttf")).into(),
    );
    fonts.font_data.insert(
        HEADING_FAMILY.into(),
        FontData::from_static(include_bytes!("../../GeistSemiBold.ttf")).into(),
    );
    fonts.font_data.insert(
        MEDIUM_FAMILY.into(),
        FontData::from_static(include_bytes!("../../GeistMedium.ttf")).into(),
    );
    fonts.font_data.insert(
        "JetBrainsMono".into(),
        FontData::from_static(include_bytes!("../../JetBrainsMono.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Name(HEADING_FAMILY.into()))
        .or_default()
        .push(HEADING_FAMILY.into());
    fonts
        .families
        .entry(FontFamily::Name(MEDIUM_FAMILY.into()))
        .or_default()
        .push(MEDIUM_FAMILY.into());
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
    // Поля/комбо макета — радиус 3px (RADIUS_TAG, DESIGN.md rounded-sm);
    // кнопки с явным радиусом 4px ставят свой в хелперах виджетов.
    v.widgets.inactive.corner_radius = CornerRadius::same(RADIUS_TAG);
    v.widgets.hovered.bg_fill = alpha(SURFACE_HIGH, 240);
    v.widgets.hovered.weak_bg_fill = alpha(SURFACE_HIGH, 240);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.hovered.corner_radius = CornerRadius::same(RADIUS_CONTAINER);
    v.widgets.active.bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.weak_bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.active.corner_radius = CornerRadius::same(RADIUS_CONTAINER);
    v.widgets.open.bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.weak_bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.open.corner_radius = CornerRadius::same(RADIUS_TAG);
    v.window_corner_radius = CornerRadius::same(RADIUS_MODAL);
    v.menu_corner_radius = CornerRadius::same(RADIUS_CONTAINER);
    ctx.set_visuals(v);

    // Высота контролов макета (CONTROL_H вместо щели 20pt egui):
    // interact_size.y тянет TextEdit и ComboBox, button_padding — их
    // внутренние поля (у TextEdit inner_margin берётся оттуда же).
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.interact_size.y = CONTROL_H;
        style.spacing.button_padding = egui::vec2(SPACE_10, BUTTON_PADDING_Y);
        // Скролл — один на все экраны (аудит P1-10): полоса толщиной
        // SCROLL_BAR_WIDTH, ручка в цвете фона — пресет floating красит
        // её светлым fg-штрихом (белая полоса аудита S1 на доске).
        style.spacing.scroll.bar_width = SCROLL_BAR_WIDTH;
        style.spacing.scroll.foreground_color = false;
    });
}

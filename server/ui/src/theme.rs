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
/// Тёмный текст на сплошной красной заливке (on-error эталона).
pub const ON_ERROR: Color32 = Color32::from_rgb(0x2b, 0x09, 0x09);
/// Янтарь баннера секрета OAuth-клиента (S11 #2508, amber-500 макета).
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);
pub const SUCCESS: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);

/// Тот же цвет с заданной альфой (полупрозрачные слои макета).
pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Радиусы макета (DESIGN.md v2.4.0, #2551 S1): теги и поля — 3px
/// (`rounded-sm`), контейнеры, кнопки и окна модалок — 4px
/// (`rounded`; DESIGN.md: «модалки» в единой 3–4px геометрии, класс
/// окна эталона — `rounded`). `rounded-full` разрешён только орбам
/// фона и точкам-индикаторам; пилюли — прямоугольные теги.
pub const RADIUS_TAG: u8 = 3;
pub const RADIUS_CONTAINER: u8 = 4;
pub const RADIUS_MODAL: u8 = 4;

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
        // Плотнее (#2598): прежние 120 на тёмном фоне растворяли
        // нейтральные чипы (счётчики, «Низкий» приоритет) в фон.
        bg: alpha(SURFACE_HIGHEST, 210),
        border: alpha(BORDER, 255),
    }
}

/// Подписи пилюль и селектов — одни слова (#2443 ревью C2): короткие
/// формы доски с заглавной буквы; те же строки живут в
/// KIND_OPTIONS/PRIORITY_OPTIONS/COMPLEXITY_OPTIONS (app.rs), пин —
/// тест options_match_pill_labels в app.rs.
pub fn priority_pill(priority: &str) -> (&'static str, Pill) {
    // Точка среднего приоритета доски — голубая #7eb6f7 эталона
    // (#2531 S3; прежний серый pill_dim расходился с макетом).
    match priority {
        "high" => ("Высокий", pill(ERROR)),
        "low" => ("Низкий", pill_dim()),
        _ => ("Средний", pill(SKY)),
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

/// Имя семейства заголовков (Geist SemiBold, #2531 S1): отдельный
/// инстансированный файл веса 600 — epaint 0.37 публичный FontData
/// variation-координат не expose-ит, variable-файл вес задать не даёт.
pub const HEADING_FAMILY: &str = "GeistSemi";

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

/// Одна глитч-копия заголовка: прозрачность, сдвиг и clip-полосы
/// (inset сверху/снизу в процентах высоты, как CSS clip-path).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlitchCopy {
    pub opacity: f32,
    pub dx: f32,
    pub dy: f32,
    pub clip_top: f32,
    pub clip_bottom: f32,
}

/// Фаза глитч-заголовка (#2531 S1): мятная и голубая копии.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlitchPhase {
    pub mint: Option<GlitchCopy>,
    pub sky: Option<GlitchCopy>,
}

/// Кинематографические ключи эталона (login/index.html, период 5.5s):
/// (доля периода, opacity, dx, dy, clip_top%, clip_bottom%).
type GlitchKey = (f32, f32, f32, f32, f32, f32);
const GLITCH_MINT_KEYS: [GlitchKey; 4] = [
    (0.91, 0.0, 0.0, 0.0, 0.0, 0.0),
    (0.92, 0.8, -2.0, 1.0, 12.0, 58.0),
    (0.94, 0.8, 2.0, -1.0, 62.0, 10.0),
    (0.96, 0.0, 0.0, 0.0, 0.0, 0.0),
];
const GLITCH_SKY_KEYS: [GlitchKey; 4] = [
    (0.92, 0.0, 0.0, 0.0, 0.0, 0.0),
    (0.93, 0.75, 2.0, -1.0, 40.0, 30.0),
    (0.95, 0.75, -2.0, 1.0, 8.0, 70.0),
    (0.97, 0.0, 0.0, 0.0, 0.0, 0.0),
];

fn glitch_at(keys: &[GlitchKey], frac: f32) -> Option<GlitchCopy> {
    let lerp = |i: usize, j: usize, t: f32, pick: fn(&GlitchKey) -> f32| {
        pick(&keys[i]) + (pick(&keys[j]) - pick(&keys[i])) * t
    };
    let i = keys
        .windows(2)
        .position(|w| frac >= w[0].0 && frac <= w[1].0)?;
    let span = keys[i + 1].0 - keys[i].0;
    let t = if span > 0.0 {
        (frac - keys[i].0) / span
    } else {
        0.0
    };
    let copy = GlitchCopy {
        opacity: lerp(i, i + 1, t, |k| k.1),
        dx: lerp(i, i + 1, t, |k| k.2),
        dy: lerp(i, i + 1, t, |k| k.3),
        clip_top: lerp(i, i + 1, t, |k| k.4),
        clip_bottom: lerp(i, i + 1, t, |k| k.5),
    };
    (copy.opacity > 0.001).then_some(copy)
}

/// Фаза глитч-заголовка по времени анимации (чистая функция, пин —
/// тест audit_2531): вне всплеск-окон копий нет; при hover обе
/// копии opacity 0.75 (CSS :hover эталона).
pub fn glitch_phase(t_secs: f32, hovered: bool) -> GlitchPhase {
    let frac = (t_secs / 5.5).rem_euclid(1.0);
    let mint = glitch_at(&GLITCH_MINT_KEYS, frac);
    let sky = glitch_at(&GLITCH_SKY_KEYS, frac);
    if !hovered {
        return GlitchPhase { mint, sky };
    }
    let with_hover = |copy: Option<GlitchCopy>, key: (f32, f32, f32, f32)| {
        let (dx, dy, top, bottom) = key;
        Some(copy.unwrap_or(GlitchCopy {
            opacity: 0.75,
            dx,
            dy,
            clip_top: top,
            clip_bottom: bottom,
        }))
        .map(|c| GlitchCopy { opacity: 0.75, ..c })
    };
    GlitchPhase {
        mint: with_hover(mint, (-2.0, 1.0, 12.0, 58.0)),
        sky: with_hover(sky, (2.0, -1.0, 40.0, 30.0)),
    }
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Geist".into(),
        FontData::from_static(include_bytes!("../Geist.ttf")).into(),
    );
    fonts.font_data.insert(
        HEADING_FAMILY.into(),
        FontData::from_static(include_bytes!("../GeistSemiBold.ttf")).into(),
    );
    fonts.font_data.insert(
        "JetBrainsMono".into(),
        FontData::from_static(include_bytes!("../JetBrainsMono.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Name(HEADING_FAMILY.into()))
        .or_default()
        .push(HEADING_FAMILY.into());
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
    v.widgets.hovered.corner_radius = CornerRadius::same(4);
    v.widgets.active.bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.weak_bg_fill = alpha(SURFACE_HIGH, 250);
    v.widgets.active.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.active.corner_radius = CornerRadius::same(4);
    v.widgets.open.bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.weak_bg_fill = alpha(FIELD_BG, 250);
    v.widgets.open.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.open.corner_radius = CornerRadius::same(RADIUS_TAG);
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

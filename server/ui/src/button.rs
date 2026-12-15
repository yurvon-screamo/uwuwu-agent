//! Единая кнопочная система (аудит лэйаута, P1-9): одна штатная кнопка
//! egui с вариантами. Прежде первичную кнопку писали пять раз, три —
//! пейтером с ручным хит-эреалом через `Sense::click` (вход, «Отправить»,
//! опасные подтверждения) и ещё одна ветка — пейтером для широкой. Теперь
//! хит-эреал, hover, курсор и дерево доступности ведёт egui: иконки —
//! атомы `Paint` внутри кнопки, ширина — `add_sized` (текст по центру
//! раскладкой, не пейтером).

use crate::theme::{self, CONTROL_H, SPACE_6};
use egui::{Color32, CornerRadius, RichText, Stroke};

/// Иконка слева от текста (глифы — [`crate::icons`]).
#[derive(Clone, Copy)]
pub enum Icon {
    Logout,
    Send,
    Trash,
}

/// Коробки иконок, точки: входят в высоту кнопки вместе с полями.
const LOGOUT_BOX: egui::Vec2 = egui::vec2(18.0, 20.0);
const SEND_BOX: egui::Vec2 = egui::vec2(15.0, 15.0);
const TRASH_BOX: egui::Vec2 = egui::vec2(16.0, 14.0);

#[derive(Clone, Copy, PartialEq)]
enum Variant {
    Primary,
    Danger,
    DangerOutline,
    Ghost,
}

/// Кнопка макета: штатный `egui::Button` высотой [`CONTROL_H`],
/// вариант заливки, необязательная иконка и минимальная ширина.
/// Недоступная кнопка рисуется приглушённой палитрой (не «болотом»
/// `add_enabled(false)`, #2443) и не ловит клик, оставаясь в дереве.
pub struct Btn<'a> {
    text: &'a str,
    name: Option<&'a str>,
    enabled: bool,
    variant: Variant,
    icon: Option<Icon>,
    min_w: f32,
}

impl<'a> Btn<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            name: None,
            enabled: true,
            variant: Variant::Primary,
            icon: None,
            min_w: 0.0,
        }
    }

    /// Доступное имя, если видимый текст длиннее канонического (#2371).
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Сплошная красная — деструктивное подтверждение («Отозвать»,
    /// «Удалить задачу»).
    pub fn danger(mut self) -> Self {
        self.variant = Variant::Danger;
        self
    }

    /// Красный тинт с рамкой и красным текстом.
    pub fn danger_outline(mut self) -> Self {
        self.variant = Variant::DangerOutline;
        self
    }

    /// Прозрачная с рамкой — вторичное действие футера.
    pub fn ghost(mut self) -> Self {
        self.variant = Variant::Ghost;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Минимальная ширина (форма входа — на всю колонку): текст и
    /// иконка встают по центру раскладкой.
    pub fn wide(mut self, min_w: f32) -> Self {
        self.min_w = min_w;
        self
    }

    /// Рисует кнопку; возвращает клик по доступной кнопке.
    pub fn show(self, ui: &mut egui::Ui) -> bool {
        let (fill, stroke, fg) = palette(self.variant, self.enabled);
        let mut text = RichText::new(self.text);
        if let Some(fg) = fg {
            text = text.color(fg);
        }
        let mut atoms = egui::Atoms::new(());
        if let Some(icon) = self.icon {
            atoms.push_right(icon_atom(icon));
        }
        atoms.push_right(text);
        let mut button = egui::Button::new(atoms)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
            .min_size(egui::vec2(self.min_w, CONTROL_H));
        if self.icon.is_some() {
            button = button.gap(SPACE_6);
        }
        let resp = if self.min_w > 0.0 {
            ui.add_sized([self.min_w, CONTROL_H], button)
        } else {
            ui.add(button)
        };
        let resp = resp.accessible_name(self.name.unwrap_or(self.text));
        let glowing = self.enabled && self.variant == Variant::Primary;
        if glowing {
            primary_hover_glow(ui, &resp);
        }
        // Disabled не выглядит кликабельной (#2443 ревью L4): виджет
        // добавлен включённым в egui-смысле, курсор глушим явно.
        let cursor = if self.enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        };
        self.enabled && resp.on_hover_cursor(cursor).clicked()
    }
}

/// Заливка, рамка и цвет текста по варианту и доступности; `None` —
/// цвет текста оставляет egui (ghost).
fn palette(variant: Variant, enabled: bool) -> (Color32, Stroke, Option<Color32>) {
    match (variant, enabled) {
        (_, false) => (
            theme::SURFACE_HIGHEST,
            Stroke::new(1.0, theme::BORDER),
            Some(theme::TEXT_DIM),
        ),
        (Variant::Primary, true) => (theme::MINT, Stroke::NONE, Some(theme::ON_MINT)),
        (Variant::Danger, true) => (
            theme::ERROR,
            Stroke::new(1.0, theme::ERROR),
            Some(theme::ON_ERROR),
        ),
        (Variant::DangerOutline, true) => (
            theme::alpha(theme::ERROR, 64),
            Stroke::new(1.0, theme::alpha(theme::ERROR, 190)),
            Some(theme::ERROR),
        ),
        (Variant::Ghost, true) => (Color32::TRANSPARENT, Stroke::new(1.0, theme::BORDER), None),
    }
}

/// Атом иконки: рисуется в цвет текста кнопки (`fallback_text_color`).
fn icon_atom(icon: Icon) -> egui::Atom<'static> {
    match icon {
        Icon::Logout => egui::Atom::paint(LOGOUT_BOX, |ui, args| {
            crate::icons::logout_glyph(ui.painter(), args.rect, args.fallback_text_color);
        }),
        Icon::Send => egui::Atom::paint(SEND_BOX, |ui, args| {
            crate::icons::send_glyph(ui.painter(), args.rect, args.fallback_text_color);
        }),
        Icon::Trash => egui::Atom::paint(TRASH_BOX, |ui, args| {
            crate::icons::trash_glyph(ui.painter(), args.rect, args.fallback_text_color);
        }),
    }
}

/// Слои свечения primary-кнопки макета (#2551 S1): тень эталона только
/// на hover (`hover:shadow-[0_0_20px_rgba(143,209,181,0.28)]`); в покое
/// кнопка плоская. CSS box-shadow egui не умеет — три слоя
/// полупрозрачных обводок убывающей альфы приближают blur.
pub fn primary_glow_layers(hovered: bool) -> [(f32, f32, u8); 3] {
    if !hovered {
        return [(0.0, 0.0, 0); 3];
    }
    [(8.0, 6.0, 39), (5.0, 5.0, 66), (2.5, 4.0, 108)]
}

fn primary_hover_glow(ui: &egui::Ui, resp: &egui::Response) {
    if !resp.hovered() {
        return;
    }
    for (expand, width, alpha) in primary_glow_layers(true) {
        ui.painter().rect_stroke(
            resp.rect.expand(expand),
            CornerRadius::same(theme::RADIUS_CONTAINER + 5),
            Stroke::new(width, theme::alpha(theme::MINT, alpha)),
            egui::StrokeKind::Inside,
        );
    }
}

/// Первичная кнопка: сплошной mint, тёмный текст.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> bool {
    Btn::new(text).show(ui)
}

/// Первичная кнопка с явным доступным именем (видимый текст — макетный).
pub fn primary_button_named(ui: &mut egui::Ui, text: &str, name: &str) -> bool {
    Btn::new(text).name(name).show(ui)
}

/// Первичная кнопка с условием доступности (форма не заполнена и т.п.);
/// `danger` — сплошная красная (E4 #2425).
pub fn primary_button_enabled(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    name: Option<&str>,
    danger: bool,
) -> bool {
    let btn = Btn::new(text).enabled(enabled);
    let btn = match name {
        Some(name) => btn.name(name),
        None => btn,
    };
    if danger {
        btn.danger().show(ui)
    } else {
        btn.show(ui)
    }
}

/// Та же кнопка минимальной ширины `width` (форма входа — во всю
/// колонку, S3 #2508).
pub fn primary_button_enabled_wide(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    name: Option<&str>,
    danger: bool,
    width: f32,
) -> bool {
    let btn = Btn::new(text).enabled(enabled).wide(width);
    let btn = match name {
        Some(name) => btn.name(name),
        None => btn,
    };
    if danger {
        btn.danger().show(ui)
    } else {
        btn.show(ui)
    }
}

/// Опасное действие: красная рамка, заливка-тинт, красный текст.
pub fn danger_button(ui: &mut egui::Ui, text: &str, name: Option<&str>) -> bool {
    let btn = Btn::new(text).danger_outline();
    match name {
        Some(name) => btn.name(name).show(ui),
        None => btn.show(ui),
    }
}

/// Вторичная кнопка футера: рамка + обычный текст.
pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> bool {
    Btn::new(text).ghost().show(ui)
}

/// Mint-кнопка «Войти» публичной шапки (#2551 S7): иконка входа слева
/// от текста.
pub fn login_primary_button(ui: &mut egui::Ui, text: &str, name: &str) -> bool {
    Btn::new(text).name(name).icon(Icon::Logout).show(ui)
}

/// Primary-кнопка с самолётиком (#2551 S4): «Отправить» формы комментария.
pub fn send_primary_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    Btn::new(text)
        .name(name)
        .enabled(enabled)
        .icon(Icon::Send)
        .show(ui)
}

/// Красная первичная кнопка подтверждения (#2531 S1/S8): сплошная
/// заливка, тёмный текст без иконок.
pub fn danger_primary_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    Btn::new(text).name(name).enabled(enabled).danger().show(ui)
}

/// Опасная кнопка подтверждения удаления эталона (#2551 S4/S6): тинт
/// `bg-error/15`, рамка, красный текст и корзина.
pub fn danger_outline_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    Btn::new(text)
        .name(name)
        .enabled(enabled)
        .danger_outline()
        .icon(Icon::Trash)
        .show(ui)
}

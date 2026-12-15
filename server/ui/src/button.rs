//! Единая кнопочная система (аудит лэйаута, P1-9): штатная кнопка egui с
//! вариантами. Прежде первичную кнопку писали пять раз, четыре — пейтером
//! с ручным хит-эреалом через `Sense::click`. Теперь хит-эреал, hover, курсор
//! и дерево доступности ведёт egui: иконки — атомы `Paint`, ширина — `add_sized`.

use crate::theme::{self, CONTROL_H, SPACE_6};
use egui::{Color32, CornerRadius, RichText, Stroke};

/// Иконка слева от текста (глифы — [`crate::icons`]).
#[derive(Clone, Copy)]
pub enum Icon {
    Logout,
    Send,
    Trash,
    /// Скрепка «Прикрепить» (#2654 S3): атом с gap — прежний
    /// пейтер поверх текста с ведущими пробелами слипался с текстом.
    Attach,
}

/// Коробки иконок, точки: входят в высоту кнопки вместе с полями.
const LOGOUT_BOX: egui::Vec2 = egui::vec2(18.0, 20.0);
const SEND_BOX: egui::Vec2 = egui::vec2(15.0, 15.0);
const TRASH_BOX: egui::Vec2 = egui::vec2(16.0, 14.0);
const ATTACH_BOX: egui::Vec2 = egui::vec2(15.0, 15.0);

#[derive(Clone, Copy, PartialEq)]
enum Variant {
    Primary,
    Danger,
    DangerOutline,
    Ghost,
}

/// Кнопка макета: штатный `egui::Button` высотой [`CONTROL_H`] с вариантом
/// заливки, необязательной иконкой и минимальной шириной. Недоступная
/// рисуется приглушённой палитрой (#2443), не ловит клик и остаётся в дереве.
pub struct Btn<'a> {
    text: &'a str,
    name: Option<&'a str>,
    enabled: bool,
    variant: Variant,
    icon: Option<Icon>,
    min_w: f32,
    height: f32,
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
            height: CONTROL_H,
        }
    }

    /// Доступное имя, если видимый текст длиннее канонического (#2371).
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Доступное имя, если оно есть (иначе — видимый текст).
    pub fn name_opt(mut self, name: Option<&'a str>) -> Self {
        self.name = name;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Сплошная красная — деструктивное подтверждение.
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

    /// Минимальная ширина (форма входа): содержимое встаёт по центру.
    pub fn wide(mut self, min_w: f32) -> Self {
        self.min_w = min_w;
        self
    }

    /// Высота контрола (форма входа эталона py-2.5: CONTROL_H_LG).
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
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
            .min_size(egui::vec2(self.min_w, self.height));
        if self.icon.is_some() {
            button = button.gap(SPACE_6);
        }
        let resp = if self.min_w > 0.0 {
            ui.add_sized([self.min_w, self.height], button)
        } else {
            ui.add(button)
        };
        let resp = resp.accessible_name(self.name.unwrap_or(self.text));
        let glowing = self.enabled && self.variant == Variant::Primary;
        if glowing {
            primary_hover_glow(ui, &resp);
        }
        // Disabled не выглядит кликабельной (#2443 ревью L4).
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
        Icon::Attach => egui::Atom::paint(ATTACH_BOX, |ui, args| {
            crate::icons::clip_icon_at(ui.painter(), args.rect, 15.0, args.fallback_text_color);
        }),
    }
}

/// Слои свечения primary-кнопки (#2551 S1): тень эталона только на
/// hover; три полупрозрачные обводки приближают CSS box-shadow.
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

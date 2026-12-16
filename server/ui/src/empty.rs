//! Единое пустое состояние экрана (аудит лэйаута, P1-8): карточка с
//! рамкой, слот иконки, заголовок, подпись и необязательное действие.
//! Прежде цели, расписание и вика звали общий `empty_state`, а проекты,
//! устройства и подключения копировали «иконка в рамке + заголовок +
//! кнопка» тремя реализациями с другим кеглем заголовка и боксом.
//! Канонический вид — S2 #2508; без иконки — компактная плашка одной
//! строкой (эталон secrets_empty).

use crate::button::Btn;
use crate::theme;
use egui::{CornerRadius, RichText, Stroke};

/// Слот иконки пустого состояния.
pub enum EmptyIcon {
    /// Глиф моно-кеглем в квадратном боксе.
    Glyph(String),
    /// Нарисованная иконка по центру того же бокса (кегль — [`ICON_SIZE`]).
    Painted(fn(&mut egui::Ui, f32)),
}

/// Квадратный бокс иконки пустого состояния.
const ICON_BOX: f32 = 40.0;
/// Кегль нарисованной иконки в боксе.
const ICON_SIZE: f32 = 20.0;

/// Пустое состояние: [`empty_state`] рисует его и возвращает клик по
/// кнопке. Собирается строителем от [`Empty::new`].
pub struct Empty<'a> {
    icon: Option<EmptyIcon>,
    title: String,
    subtitle: String,
    /// (видимый текст, доступное имя) первичной кнопки под подписью.
    action: Option<(&'a str, &'a str)>,
    /// Воздух карточки по вертикали; по горизонтали — 24.
    pad_y: f32,
    /// Ширина подписи эталона (devices_empty max-w-md, #2654 S7).
    subtitle_max_w: Option<f32>,
}

impl<'a> Empty<'a> {
    pub fn new(title: &str) -> Self {
        Self {
            icon: None,
            title: title.into(),
            subtitle: String::new(),
            action: None,
            pad_y: theme::SPACE_24,
            subtitle_max_w: None,
        }
    }

    /// Глиф в боксе (визуальный слот эталона).
    pub fn glyph(mut self, glyph: &str) -> Self {
        self.icon = Some(EmptyIcon::Glyph(glyph.into()));
        self
    }

    /// Нарисованная иконка в боксе.
    pub fn painted(mut self, draw: fn(&mut egui::Ui, f32)) -> Self {
        self.icon = Some(EmptyIcon::Painted(draw));
        self
    }

    pub fn subtitle(mut self, subtitle: &str) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Ограничение ширины подписи (перенос в две строки по центру).
    pub fn subtitle_max_w(mut self, w: f32) -> Self {
        self.subtitle_max_w = Some(w);
        self
    }

    /// Первичная кнопка под подписью.
    pub fn action(mut self, text: &'a str, name: &'a str) -> Self {
        self.action = Some((text, name));
        self
    }

    /// Высокая карточка эталона (projects_empty): воздух по вертикали.
    pub fn pad_y(mut self, pad_y: f32) -> Self {
        self.pad_y = pad_y;
        self
    }
}

/// Рисует пустое состояние; возвращает клик по его кнопке.
pub fn empty_state(ui: &mut egui::Ui, empty: Empty) -> bool {
    let Some(icon) = empty.icon else {
        return empty_plaque(ui, &empty.title);
    };
    let mut clicked = false;
    crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset(theme::SPACE_24, empty.pad_y))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                // Квадрат точной аллокацией (#2531 S3): фрейм в
                // vertical_centered растягивался на всю ширину карточки.
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ICON_BOX, ICON_BOX), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(
                    rect,
                    CornerRadius::same(theme::RADIUS_CONTAINER),
                    theme::SURFACE_HIGH,
                );
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(theme::RADIUS_CONTAINER),
                    Stroke::new(1.0, theme::BORDER),
                    egui::StrokeKind::Inside,
                );
                match icon {
                    EmptyIcon::Glyph(glyph) => {
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            egui::FontId::monospace(theme::TEXT_20),
                            theme::MINT,
                        );
                    }
                    EmptyIcon::Painted(draw) => {
                        let icon_rect = egui::Rect::from_center_size(
                            rect.center(),
                            egui::vec2(ICON_SIZE, ICON_SIZE),
                        );
                        let builder = egui::UiBuilder::new().max_rect(icon_rect).layout(
                            egui::Layout::centered_and_justified(egui::Direction::TopDown),
                        );
                        ui.scope_builder(builder, |ui| draw(ui, ICON_SIZE));
                    }
                }
                ui.add_space(theme::SPACE_12);
                ui.label(theme::heading(&empty.title, theme::TEXT_16, theme::TEXT));
                if !empty.subtitle.is_empty() {
                    ui.add_space(theme::SPACE_6);
                    match empty.subtitle_max_w {
                        Some(max_w) => {
                            ui.scope(|ui| {
                                ui.set_max_width(max_w);
                                ui.label(RichText::new(&empty.subtitle).color(theme::TEXT_DIM));
                            });
                        }
                        None => {
                            ui.label(RichText::new(&empty.subtitle).color(theme::TEXT_DIM));
                        }
                    }
                }
                if let Some((text, name)) = empty.action {
                    ui.add_space(theme::SPACE_16);
                    clicked = Btn::new(text).name(name).show(ui);
                }
            });
        });
    clicked
}

/// Компактная плашка без иконки: карточка с одной приглушённой строкой.
fn empty_plaque(ui: &mut egui::Ui, title: &str) -> bool {
    crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset(theme::SPACE_16, theme::SPACE_18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).color(theme::TEXT_DIM));
            });
        });
    false
}

//! Браузер документов: список слева, чтение справа — карточками одной
//! высоты на всё тело страницы; телефонная ширина — список (треть
//! высоты) над чтением. Один каркас для вики и гостевой документации
//! (аудит лэйаута, P1-10): прежде две копии «список слева, документ
//! справа» с разной внутренней геометрией; параметр — ширина списка.

use crate::theme;
use egui::Vec2;

/// Ширина списка в широкой раскладке: дерево документации проекта,
/// разделы гостевого справочника (эталоны S7/S9 #2508).
pub const WIKI_LIST: f32 = 220.0;
pub const PUBLIC_LIST: f32 = 280.0;

/// Минимальная высота тела: ниже скроллы панелей схлопываются (#2548).
const MIN_BODY_H: f32 = 160.0;
const MIN_PANE_H: f32 = 120.0;
const MIN_READ_W: f32 = 160.0;
/// Доля высоты тела под список в телефонном стеке.
/// 0.45 (#2654 S6): при 0.35 активная строка с подстроками вложений
/// срезалась нижним краем панели на experience-mobile.
const STACKED_LIST_SHARE: f32 = 0.45;

/// Панель браузера — какая из двух карточек рисуется.
#[derive(Clone, Copy, PartialEq)]
pub enum DocPane {
    List,
    Read,
}

pub struct DocBrowser {
    list_w: f32,
}

impl DocBrowser {
    /// `list_w` — ширина карточки списка в широкой раскладке.
    pub const fn new(list_w: f32) -> Self {
        Self { list_w }
    }

    /// Рисует обе карточки в колонке `w × h`; `stacked` — телефонная
    /// раскладка. `panes` рисует содержимое карточки по её роли.
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        stacked: bool,
        w: f32,
        h: f32,
        mut panes: impl FnMut(&mut egui::Ui, DocPane),
    ) {
        if stacked {
            let list_h = (h * STACKED_LIST_SHARE).max(MIN_PANE_H);
            let read_h = (h - list_h - theme::SPACE_12).max(MIN_PANE_H);
            Self::pane(ui, egui::vec2(w, list_h), &mut panes, DocPane::List);
            ui.add_space(theme::SPACE_12);
            Self::pane(ui, egui::vec2(w, read_h), &mut panes, DocPane::Read);
            return;
        }
        let body_h = h.max(MIN_BODY_H);
        let list_w = self.list_w;
        ui.allocate_ui_with_layout(
            Vec2::new(w, body_h),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                Self::pane(ui, Vec2::new(list_w, body_h), &mut panes, DocPane::List);
                ui.add_space(theme::SPACE_16);
                let read_w = (w - list_w - theme::SPACE_16).max(MIN_READ_W);
                Self::pane(ui, Vec2::new(read_w, body_h), &mut panes, DocPane::Read);
            },
        );
    }

    /// Карточка-оболочка панели заданного размера.
    fn pane(
        ui: &mut egui::Ui,
        size: Vec2,
        panes: &mut dyn FnMut(&mut egui::Ui, DocPane),
        pane: DocPane,
    ) {
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            // Панель списка — без горизонтальных полей (#2654 S6):
            // активная строка дерева/разделов тянется от края до
            // края панели, как в эталонах docs/public_docs.
            let frame = if pane == DocPane::List {
                crate::page::card_frame(theme::SURFACE_LOW)
                    .inner_margin(theme::inset(0.0, theme::SPACE_16))
            } else {
                crate::page::card_frame(theme::SURFACE_LOW)
            };
            frame.show(ui, |ui| panes(ui, pane));
        });
    }
}

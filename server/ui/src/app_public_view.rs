//! Тело гостевого экрана публичной документации (#2446): заголовок
//! справочника, список разделов и чтение статьи.

use super::app::App;
use crate::public::{entry_matches, PublicLoad};
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

impl App {
    pub(crate) fn public_body(&mut self, ui: &mut egui::Ui) {
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let w = avail_w.min(1024.0);
        let side = ((avail_w - w) / 2.0).max(0.0);
        ui.horizontal_top(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_max_width(w);
                self.public_heading(ui, avail_w < 620.0);
                ui.add_space(12.0);
                match self.public.load.clone() {
                    PublicLoad::Loading => {
                        ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    }
                    PublicLoad::Failed(e) => {
                        ui.label(RichText::new(e).color(theme::ERROR));
                        ui.add_space(8.0);
                        if widgets::ghost_button(ui, "Повторить") {
                            self.ensure_public_loaded(true);
                        }
                    }
                    PublicLoad::Loaded => {
                        if avail_w < 620.0 {
                            self.public_stacked(ui, w, avail_h);
                        } else {
                            self.public_columns(ui, w, avail_h);
                        }
                    }
                }
            });
        });
    }

    /// Заголовок справочника — H1 гайда из DTO; счётчик — живой.
    fn public_heading(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let title = if self.public.guide_title.is_empty() {
            "Документация".to_string()
        } else {
            self.public.guide_title.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).size(22.0).strong().color(theme::TEXT));
            if self.public.load == PublicLoad::Loaded {
                let n = self.public.entries.len();
                ui.label(
                    RichText::new(widgets::plural(n, "статья", "статьи", "статей"))
                        .color(theme::TEXT_DIM),
                );
            }
        });
        if narrow && self.public.load == PublicLoad::Loaded {
            ui.add_space(8.0);
            self.public_search(ui, ui.available_width());
        }
    }

    fn public_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, add);
    }

    /// Широкая раскладка макета: список 280px слева, чтение справа.
    fn public_columns(&mut self, ui: &mut egui::Ui, w: f32, avail_h: f32) {
        let body_h = (avail_h - 64.0).max(160.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, body_h),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(280.0, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| Self::public_card(ui, |ui| self.public_list_pane(ui)),
                );
                ui.add_space(16.0);
                ui.allocate_ui_with_layout(
                    egui::vec2((w - 296.0).max(160.0), body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| Self::public_card(ui, |ui| self.public_reader(ui)),
                );
            },
        );
    }

    /// Узкая ширина макета: список и чтение стопкой карточками.
    fn public_stacked(&mut self, ui: &mut egui::Ui, w: f32, avail_h: f32) {
        let list_h = ((avail_h - 120.0) * 0.35).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, list_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| Self::public_card(ui, |ui| self.public_list_pane(ui)),
        );
        ui.add_space(12.0);
        let main_h = (avail_h - 120.0 - list_h - 12.0).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, main_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| Self::public_card(ui, |ui| self.public_reader(ui)),
        );
    }

    /// Список разделов: группы по `##`, статьи, активная подсвечена.
    fn public_list_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("РАЗДЕЛЫ")
                .monospace()
                .size(12.0)
                .color(theme::TEXT_DIM),
        );
        ui.separator();
        let query = self.public.query.to_lowercase();
        let entries = self.public.entries.clone();
        let active = self.public.active.clone();
        let mut opened: Option<String> = None;
        let mut last_group: Option<String> = None;
        let mut shown = 0usize;
        ScrollArea::vertical()
            .id_salt("public_list_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in entries.iter().filter(|e| entry_matches(e, &query)) {
                    shown += 1;
                    if last_group.as_deref() != Some(entry.group.as_str()) {
                        last_group = Some(entry.group.clone());
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(entry.group.clone())
                                .strong()
                                .color(theme::TEXT),
                        );
                    }
                    let is_active = active.as_deref() == Some(entry.slug.as_str());
                    if ui
                        .selectable_label(is_active, entry.title.clone())
                        .clicked()
                        && !is_active
                    {
                        opened = Some(entry.slug.clone());
                    }
                }
                if shown == 0 {
                    ui.add_space(8.0);
                    let text = if query.is_empty() {
                        "Статей пока нет"
                    } else {
                        "Ничего не найдено"
                    };
                    ui.label(RichText::new(text).color(theme::TEXT_DIM));
                }
            });
        if let Some(slug) = opened {
            self.open_public_doc(slug);
        }
    }

    /// Чтение статьи: крошки группа/слаг, заголовок, markdown-тело
    /// существующим рендером авторизованной вики.
    fn public_reader(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .id_salt("public_reader_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.public.doc_loading && self.public.doc.is_none() {
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    return;
                }
                if let Some(err) = self.public.doc_error.clone() {
                    ui.label(RichText::new(err).color(theme::ERROR));
                    ui.add_space(8.0);
                    if widgets::ghost_button(ui, "Повторить") {
                        if let Some(slug) = self.public.active.clone() {
                            self.open_public_doc(slug);
                        }
                    }
                    return;
                }
                let Some(doc) = self.public.doc.clone() else {
                    ui.label(RichText::new("Выберите статью").color(theme::TEXT_DIM));
                    return;
                };
                let group = self
                    .public
                    .entries
                    .iter()
                    .find(|e| e.slug == doc.slug)
                    .map(|e| e.group.clone())
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!("{group} / {}", doc.slug))
                        .size(12.0)
                        .monospace()
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(&doc.title)
                        .size(24.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add_space(12.0);
                widgets::markdown(ui, &mut self.commonmark, &doc.body);
            });
    }
}

//! Тело гостевого экрана публичной документации (#2446): заголовок
//! справочника, список разделов и чтение статьи.

use super::app::App;
use crate::public::entry_matches;
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

impl App {
    /// Гость видит тот же каркас страницы, что и авторизованные
    /// экраны: колонка по центру, шапка страницы из `page`, ниже —
    /// список разделов и чтение карточками на оставшуюся высоту.
    pub(crate) fn public_body(&mut self, ui: &mut egui::Ui) {
        let stacked = crate::page::is_mobile(ui.available_width());
        crate::page::column(ui, |ui| {
            self.public_heading(ui);
            match self.public.entries.clone() {
                crate::load::Load::Loading => {
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                }
                crate::load::Load::Failed(e) => {
                    ui.label(RichText::new(e).color(theme::ERROR));
                    ui.add_space(theme::SPACE_8);
                    if crate::button::ghost_button(ui, "Повторить") {
                        self.ensure_public_loaded(true);
                    }
                }
                crate::load::Load::Done(_) => {
                    if stacked {
                        self.public_search(ui, ui.available_width());
                    }
                    let w = ui.available_width();
                    let h = ui.available_height();
                    if stacked {
                        self.public_stacked(ui, w, h);
                    } else {
                        self.public_columns(ui, w, h);
                    }
                }
            }
        });
    }

    /// Заголовок справочника — H1 гайда из DTO (без глитча: у эталона
    /// public_docs нет `data-text`) в общей шапке страницы; счётчик
    /// статей живёт в шапке сайдбара «РАЗДЕЛЫ», не у заголовка.
    fn public_heading(&mut self, ui: &mut egui::Ui) {
        let title = if self.public.guide_title.is_empty() {
            "Документация".to_string()
        } else {
            self.public.guide_title.clone()
        };
        crate::page::page_header(
            ui,
            crate::page::PageHead {
                title: &title,
                glitch: false,
                count_text: None,
                action: None,
                eyebrow: None,
            },
        );
    }

    /// Широкая раскладка макета: список 280px слева, чтение справа,
    /// на всю высоту тела под шапкой страницы.
    fn public_columns(&mut self, ui: &mut egui::Ui, w: f32, body_h: f32) {
        let body_h = body_h.max(160.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, body_h),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(280.0, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        crate::page::card_frame(theme::SURFACE_LOW)
                            .show(ui, |ui| self.public_list_pane(ui))
                    },
                );
                ui.add_space(theme::SPACE_16);
                ui.allocate_ui_with_layout(
                    egui::vec2((w - 296.0).max(160.0), body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        crate::page::card_frame(theme::SURFACE_LOW)
                            .show(ui, |ui| self.public_reader(ui))
                    },
                );
            },
        );
    }

    /// Узкая ширина макета: список (треть высоты тела) и чтение стопкой.
    fn public_stacked(&mut self, ui: &mut egui::Ui, w: f32, avail_h: f32) {
        let list_h = (avail_h * 0.35).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, list_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                crate::page::card_frame(theme::SURFACE_LOW).show(ui, |ui| self.public_list_pane(ui))
            },
        );
        ui.add_space(theme::SPACE_12);
        let main_h = (avail_h - list_h - 12.0).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, main_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| crate::page::card_frame(theme::SURFACE_LOW).show(ui, |ui| self.public_reader(ui)),
        );
    }

    /// Список разделов: группы по `##`, статьи, активная подсвечена.
    fn public_list_pane(&mut self, ui: &mut egui::Ui) {
        // Шапка эталона: «РАЗДЕЛЫ» слева, счётчик статей справа (#2551 S7).
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("РАЗДЕЛЫ")
                    .monospace()
                    .size(theme::TEXT_12)
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(widgets::plural(
                        self.public.entries.get().map_or(0, Vec::len),
                        "статья",
                        "статьи",
                        "статей",
                    ))
                    .size(theme::TEXT_12)
                    .color(theme::TEXT_DIM),
                );
            });
        });
        ui.separator();
        let query = self.public.query.to_lowercase();
        let entries = self.public.entries.cloned().unwrap_or_default();
        let active = self.public.active.clone();
        let mut opened: Option<String> = None;
        let mut last_group: Option<String> = None;
        let mut shown = 0usize;
        ScrollArea::vertical()
            .id_salt("public_list_scroll")
            // Панель по содержимому эталона (#2551 S7): высота списка,
            // не всего вьюпорта.
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in entries.iter().filter(|e| entry_matches(e, &query)) {
                    shown += 1;
                    if last_group.as_deref() != Some(entry.group.as_str()) {
                        last_group = Some(entry.group.clone());
                        ui.add_space(theme::SPACE_10);
                        // Группа эталона: серый КАПС с трекингом.
                        ui.label(
                            RichText::new(entry.group.to_uppercase())
                                .monospace()
                                .size(theme::TEXT_11)
                                .color(theme::TEXT_DIM),
                        );
                        ui.add_space(theme::SPACE_2);
                    }
                    let is_active = active.as_deref() == Some(entry.slug.as_str());
                    // Активный пункт эталона (#2551 S7): тёмная плашка
                    // во всю ширину, левая мятная полоска, шеврон
                    // справа — не светло-мятная заливка с белым текстом.
                    let frame = egui::Frame::new()
                        .fill(if is_active {
                            theme::SURFACE_HIGHEST
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                        .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&entry.title).color(if is_active {
                                    theme::TEXT
                                } else {
                                    theme::TEXT_DIM
                                }));
                                if is_active {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(RichText::new("›").color(theme::TEXT_DIM));
                                        },
                                    );
                                }
                            });
                        });
                    if is_active {
                        let r = frame.response.rect;
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(r.min, egui::vec2(2.0, r.height())),
                            egui::CornerRadius::same(theme::RADIUS_HAIR),
                            theme::MINT,
                        );
                    }
                    if frame.response.interact(egui::Sense::click()).clicked() && !is_active {
                        opened = Some(entry.slug.clone());
                    }
                }
                if shown == 0 {
                    ui.add_space(theme::SPACE_8);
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
                    ui.add_space(theme::SPACE_8);
                    if crate::button::ghost_button(ui, "Повторить") {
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
                    .get()
                    .and_then(|entries| entries.iter().find(|e| e.slug == doc.slug))
                    .map(|e| e.group.clone())
                    .unwrap_or_default();
                // Крошки эталона (#2551 S7): раздел голубой, слаг
                // приглушённый; заголовок статьи жирным кеглем с
                // разделительной линией под ним.
                ui.horizontal_wrapped(|ui| {
                    if !group.is_empty() {
                        ui.label(
                            RichText::new(&group)
                                .size(theme::TEXT_12)
                                .monospace()
                                .color(theme::SKY),
                        );
                        ui.label(
                            RichText::new("/")
                                .size(theme::TEXT_12)
                                .monospace()
                                .color(theme::TEXT_DIM),
                        );
                    }
                    ui.label(
                        RichText::new(&doc.slug)
                            .size(theme::TEXT_12)
                            .monospace()
                            .color(theme::TEXT_DIM),
                    );
                });
                ui.add_space(theme::SPACE_8);
                ui.label(theme::heading(&doc.title, theme::TEXT_22, theme::TEXT));
                ui.add_space(theme::SPACE_8);
                ui.separator();
                ui.add_space(theme::SPACE_12);
                widgets::markdown(ui, &mut self.commonmark, &doc.body);
            });
    }
}

//! Тело гостевого экрана публичной документации (#2446): заголовок
//! справочника, список разделов и чтение статьи.

use super::app::App;
use crate::button::Btn;
use crate::doc_browser::PUBLIC_LIST;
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
        // Ширина эталона public_docs (#2654 S6): контейнер по полям
        // шапки (правая кромка статьи — у кнопки «Войти»), без капа
        // 1150 общей колонки; высота панелей — по контенту, страница
        // скроллится целиком.
        // Своя прокрутка без капа общей колонки: page_scroll
        // вложил бы содержимое в column_width (≤1150) — эталонная
        // ширина публичного экрана идёт от полей шапки.
        egui::ScrollArea::vertical()
            .id_salt("public-page-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let w = (avail - 2.0 * crate::page::gutter(avail)).max(0.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                    ui.set_width(w);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        self.public_heading(ui);
                        match self.public.entries.clone() {
                            crate::load::Load::Loading => {
                                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                            }
                            crate::load::Load::Failed(e) => {
                                ui.label(RichText::new(e).color(theme::ERROR));
                                ui.add_space(theme::SPACE_8);
                                if Btn::new("Повторить").ghost().show(ui) {
                                    self.ensure_public_loaded(true);
                                }
                            }
                            crate::load::Load::Done(_) => {
                                if stacked {
                                    self.public_search(ui, ui.available_width());
                                    ui.add_space(theme::SPACE_12);
                                    crate::page::card_frame(theme::SURFACE_LOW)
                                        .inner_margin(theme::inset(0.0, theme::SPACE_16))
                                        .show(ui, |ui| self.public_list_pane(ui));
                                    ui.add_space(theme::SPACE_12);
                                    crate::page::card_frame(theme::SURFACE_LOW)
                                        .show(ui, |ui| self.public_reader(ui));
                                } else {
                                    ui.horizontal_top(|ui| {
                                        // Точные ширины аллокаций (#2654 S6):
                                        // scope/set_max_width не сжимают
                                        // allocation — читатель уезжал за
                                        // правый край вьюпорта.
                                        let avail = ui.available_width();
                                        let pane_h = ui.available_height();
                                        let list_w = PUBLIC_LIST.min(avail * 0.4);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(list_w, pane_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                crate::page::card_frame(theme::SURFACE_LOW)
                                                    .inner_margin(theme::inset(
                                                        0.0,
                                                        theme::SPACE_16,
                                                    ))
                                                    .show(ui, |ui| self.public_list_pane(ui));
                                            },
                                        );
                                        ui.add_space(theme::SPACE_16);
                                        let read_w = (avail - list_w - theme::SPACE_16).max(120.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(read_w, pane_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                crate::page::card_frame(theme::SURFACE_LOW)
                                                    .show(ui, |ui| self.public_reader(ui));
                                            },
                                        );
                                    });
                                }
                            }
                        }
                    });
                });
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
                count_chip_zero: false,
                action: None,
                eyebrow: None,
                separator: true,
                inline_action_mobile: false,
                action_mobile_hidden: false,
            },
        );
    }

    /// Список разделов: группы по `##`, статьи, активная подсвечена.
    fn public_list_pane(&mut self, ui: &mut egui::Ui) {
        // Шапка эталона: «РАЗДЕЛЫ» слева, счётчик статей справа (#2551 S7).
        ui.horizontal(|ui| {
            ui.add_space(theme::SPACE_16);
            ui.label(
                RichText::new("РАЗДЕЛЫ")
                    .monospace()
                    .size(theme::TEXT_12)
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(theme::SPACE_16);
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
                ui.spacing_mut().item_spacing.y = theme::SPACE_2;
                for entry in entries.iter().filter(|e| entry_matches(e, &query)) {
                    shown += 1;
                    if last_group.as_deref() != Some(entry.group.as_str()) {
                        last_group = Some(entry.group.clone());
                        ui.add_space(theme::SPACE_10);
                        // Группа эталона: серый КАПС с трекингом.
                        ui.horizontal(|ui| {
                            ui.add_space(theme::SPACE_16);
                            ui.label(
                                RichText::new(entry.group.to_uppercase())
                                    .monospace()
                                    .size(theme::TEXT_11)
                                    .color(theme::TEXT_DIM),
                            );
                        });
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
                        .inner_margin(theme::inset(theme::SPACE_12, theme::SPACE_4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&entry.title).size(theme::TEXT_12).color(
                                    if is_active {
                                        theme::TEXT
                                    } else {
                                        theme::TEXT_DIM
                                    },
                                ));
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
                    ui.horizontal(|ui| {
                        ui.add_space(theme::SPACE_16);
                        ui.label(RichText::new(text).color(theme::TEXT_DIM));
                    });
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
            // Высота по контенту (#2654 S6): страница скроллится
            // целиком, панель не тянется до низа экрана.
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if self.public.doc_loading && self.public.doc.is_none() {
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    return;
                }
                if let Some(err) = self.public.doc_error.clone() {
                    ui.label(RichText::new(err).color(theme::ERROR));
                    ui.add_space(theme::SPACE_8);
                    if Btn::new("Повторить").ghost().show(ui) {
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
                // Заголовок статьи эталона: headline-md 18 semibold;
                // линии-разделителя под ним в public_docs нет.
                ui.label(theme::heading(&doc.title, theme::TEXT_18, theme::TEXT));
                ui.add_space(theme::SPACE_12);
                widgets::markdown(ui, &mut self.commonmark, &doc.body);
            });
    }
}

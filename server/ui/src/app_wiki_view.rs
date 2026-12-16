//! Просмотр документа вики (#2414): шапка, markdown-тело,
//! блок производных «Вложений».

use super::app::App;
use super::app_wiki_tree::{TreeOut, TreeRender};
use crate::button::Btn;
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use crate::wiki::{normalize_path, tree_from_slugs};
use egui::RichText;
use std::collections::BTreeSet;

impl App {
    fn wiki_header_actions(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        // Единый хелпер порядка (#2531 S2/S7): ✎ слева, |, 🗑 справа
        // на всех ширинах (мобильная инверсия аудита снята).
        let (edit, delete) =
            widgets::icon_actions(ui, "Редактировать документ", "Удалить документ", true);
        if delete {
            self.wiki_state_mut(ctx).confirm_delete = true;
        }
        if edit {
            self.wiki_start_edit(ctx);
        }
    }

    pub(crate) fn wiki_viewer(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        let st = self.wiki_state(ctx);
        if st.doc_loading && st.doc.is_none() {
            ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            return;
        }
        if let Some(err) = &st.doc_error {
            ui.label(RichText::new(err).color(theme::ERROR));
            if Btn::new("Повторить").ghost().show(ui) {
                if let Some(slug) = st.active.clone() {
                    let st = self.wiki_state_mut(ctx);
                    st.doc_error = None;
                    st.doc_loading = true;
                    self.api.spawn_wiki_doc(
                        self.tx(),
                        ctx,
                        ctx.prefix(&self.project.clone()),
                        slug,
                    );
                }
            }
            return;
        }
        let load_failed = st.slugs.error().is_some();
        let Some(doc) = st.doc.clone() else {
            if load_failed || st.slugs.get().is_some_and(|slugs| !slugs.is_empty()) {
                ui.label(RichText::new("Выберите документ").color(theme::TEXT_DIM));
            }
            return;
        };
        // Шапка просмотра: путь и дата слева, иконки справа на той же
        // строке на любой ширине (#2531 S7, эталон docs_mobile);
        // путь занимает всю ширину минус ряд иконок и переносится.
        let prefix = ctx.prefix(&self.project.clone());
        let rel_path = doc
            .slug
            .strip_prefix(&format!("{prefix}/"))
            .unwrap_or(&doc.slug)
            .to_string();
        let updated = doc.updated.clone();
        // Иконки прижаты к правому краю всегда (#2551 S7): Grid с
        // явной шириной ячейки пути (прежняя аллокация высотой 0
        // схлопывалась, иконки липли к дате).
        let path_w = (ui.available_width() - 70.0).max(90.0);
        egui::Grid::new(("wiki_header", &doc.slug))
            .num_columns(2)
            .spacing([8.0, 0.0])
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.set_width(path_w);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(rel_path)
                                    .size(theme::TEXT_12)
                                    .monospace()
                                    .color(theme::MINT),
                            )
                            .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                        if !updated.is_empty() {
                            ui.label(
                                RichText::new(format!("· обновлён {updated}"))
                                    .size(theme::TEXT_12)
                                    .monospace()
                                    .color(theme::TEXT_DIM),
                            );
                        }
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.wiki_header_actions(ui, ctx);
                });
                ui.end_row();
            });
        ui.add_space(theme::SPACE_10);
        // Заголовок статьи эталона: headline-md 18 font-medium
        // (#2654 S6; прежде SemiBold 24). Линия под шапкой —
        // border-b блока эталона, сохранена осознанно по HTML.
        ui.label(theme::medium(&doc.title, theme::TEXT_18, theme::TEXT));
        ui.separator();
        ui.add_space(theme::SPACE_12);
        if doc.body.trim().is_empty() {
            // Пустой документ — карточка пустого состояния (S9 #2508).
            crate::empty::empty_state(
                ui,
                crate::empty::Empty::new("Пустой документ")
                    .glyph("◈")
                    .subtitle("Нажмите карандаш, чтобы написать содержимое."),
            );
        } else {
            widgets::markdown(ui, &mut self.commonmark, &doc.body);
        }
        self.wiki_viewer_attachments(ui, &doc.body);
    }

    fn wiki_viewer_attachments(&self, ui: &mut egui::Ui, body: &str) {
        let atts = crate::wiki_links::derived_attachments(body);
        if atts.is_empty() {
            return;
        }
        ui.add_space(theme::SPACE_16);
        ui.separator();
        ui.label(
            RichText::new("ВЛОЖЕНИЯ")
                .monospace()
                .size(theme::TEXT_12)
                .color(theme::TEXT_DIM),
        );
        ui.add_space(theme::SPACE_8);
        for att in &atts {
            // Картинка эталона — крупное превью (#2654 S6): та же
            // карточка, что у inline-картинок тела; файловые
            // вложения остаются строками со «Скачать».
            if att.image {
                widgets::framed_image(ui, &att.name, &att.url);
                continue;
            }
            // Карточка вложения эталона (#2531 S7): рамка, цветная
            // иконка типа, имя и «↓ Скачать» справа (размера у
            // производных ссылок нет — строка без него честнее).
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        egui::Frame::new()
                            .fill(theme::SURFACE_HIGH)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                            .inner_margin(theme::inset_all(theme::SPACE_6))
                            .show(ui, |ui| {
                                if att.image {
                                    crate::icons::image_icon(ui, 16.0, theme::MINT);
                                } else {
                                    crate::icons::clip_icon(ui, 16.0, theme::SKY);
                                }
                            });
                        let name_color = if att.image { theme::MINT } else { theme::TEXT };
                        widgets::wrap_label(
                            ui,
                            RichText::new(widgets::soft_breaks(&att.name)).color(name_color),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let url = crate::attach::absolute_url(&att.url);
                            // «Скачать» в рамке-кнопке эталона (#2551 S7),
                            // как у карточек вложений задачи.
                            let btn = egui::Button::new(
                                RichText::new("↓ Скачать")
                                    .size(theme::TEXT_12)
                                    .color(theme::TEXT_DIM),
                            )
                            .fill(egui::Color32::TRANSPARENT)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG));
                            if ui
                                .add(btn)
                                .accessible_name(format!("Скачать вложение {}", att.name))
                                .clicked()
                            {
                                ui.ctx().open_url(egui::OpenUrl { url, new_tab: true });
                            }
                        });
                    });
                });
            ui.add_space(theme::SPACE_8);
        }
    }
    pub(crate) fn wiki_tree_loaded(&mut self, ui: &mut egui::Ui, ctx: WikiCtx, prefix: &str) {
        let st = self.wiki_state(ctx);
        let mut slugs = st.slugs.cloned().unwrap_or_default();
        if let Some(edit) = &st.editing {
            if edit.is_new {
                let p = normalize_path(&edit.path);
                if !p.is_empty() && !slugs.contains(&p) {
                    slugs.push(p);
                }
            }
        }
        let active = st.active.clone();
        let collapsed: BTreeSet<String> = st.collapsed.clone();
        let draft = st
            .editing
            .as_ref()
            .filter(|e| e.is_new)
            .map(|e| normalize_path(&e.path));
        let doc_body = st
            .doc
            .as_ref()
            .filter(|d| Some(&d.slug) == active.as_ref())
            .map(|d| d.body.clone());
        let nodes = tree_from_slugs(&slugs, prefix);
        let mut out = TreeOut::default();
        egui::ScrollArea::vertical()
            .id_salt(format!("wiki_tree_{ctx:?}"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Плотность строк эталона (#2654 S6): межстрочный
                // интервал стека темы убран — pitch задают поля строк.
                ui.spacing_mut().item_spacing.y = theme::SPACE_2;
                let render = TreeRender {
                    active: active.as_deref(),
                    draft: draft.as_deref(),
                    collapsed: &collapsed,
                    active_body: doc_body.as_deref(),
                };
                for node in &nodes {
                    self.wiki_tree_node(ui, node, 0, &render, &mut out);
                }
            });
        if let Some(folder) = out.toggled.take() {
            let st = self.wiki_state_mut(ctx);
            if st.collapsed.contains(&folder) {
                st.collapsed.remove(&folder);
            } else {
                st.collapsed.insert(folder);
            }
        }
        if let Some(slug) = out.opened.take() {
            self.open_wiki_doc(ctx, slug);
        }
        if let Some(folder) = out.new_in.take() {
            self.wiki_new_doc(ctx, &folder, prefix);
        }
    }
}

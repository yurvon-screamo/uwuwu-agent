//! Просмотр документа вики (#2414): шапка, markdown-тело,
//! блок производных «Вложений».

use super::app::App;
use super::app_wiki_tree::{TreeOut, TreeRender};
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use crate::wiki::{normalize_path, tree_from_slugs};
use egui::RichText;
use std::collections::BTreeSet;

impl App {
    fn wiki_header_actions(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        // Иконки карандаша/корзины справа вверху, порядок — на всех
        // ширинах одинаковый (S9 #2508); доступные имена прежние.
        if crate::icons::icon_button(ui, true, "Удалить документ") {
            self.wiki_state_mut(ctx).confirm_delete = true;
        }
        if crate::icons::icon_button(ui, false, "Редактировать документ") {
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
            if widgets::ghost_button(ui, "Повторить") {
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
        let load_failed = matches!(st.load, crate::wiki::WikiLoad::Failed(_));
        let Some(doc) = st.doc.clone() else {
            if load_failed || !st.slugs.is_empty() {
                ui.label(RichText::new("Выберите документ").color(theme::TEXT_DIM));
            }
            return;
        };
        // Шапка просмотра: короткий относительный путь + читаемая
        // дата из DTO (DD.MM HH:MM, UTC+9 на сервере, S9 #2508);
        // действия-иконки справа вверху на любой ширине.
        let narrow = ui.available_width() < 620.0;
        let prefix = ctx.prefix(&self.project.clone());
        let rel_path = doc
            .slug
            .strip_prefix(&format!("{prefix}/"))
            .unwrap_or(&doc.slug)
            .to_string();
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(rel_path)
                        .size(12.0)
                        .monospace()
                        .color(theme::TEXT_DIM),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            if !doc.updated.is_empty() {
                ui.label(
                    RichText::new(format!("· обновлён {}", doc.updated))
                        .size(12.0)
                        .monospace()
                        .color(theme::TEXT_DIM),
                );
            }
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.wiki_header_actions(ui, ctx);
                });
            }
        });
        if narrow {
            ui.horizontal(|ui| self.wiki_header_actions(ui, ctx));
        }
        ui.add_space(10.0);
        ui.label(
            RichText::new(&doc.title)
                .size(24.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.add_space(12.0);
        if doc.body.trim().is_empty() {
            // Пустой документ — карточка пустого состояния (S9 #2508).
            widgets::empty_state(
                ui,
                "◈",
                "Пустой документ",
                "Нажмите карандаш, чтобы написать содержимое.",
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
        ui.add_space(16.0);
        ui.separator();
        ui.label(
            RichText::new("Вложения")
                .size(15.0)
                .strong()
                .color(theme::TEXT),
        );
        for att in &atts {
            ui.horizontal(|ui| {
                // Картинка подсвечена, файл — обычным текстом (Low-3).
                let color = if att.image { theme::MINT } else { theme::TEXT };
                ui.label(RichText::new(&att.name).color(color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let url = crate::attach::absolute_url(&att.url);
                    if widgets::text_button_named(
                        ui,
                        RichText::new("Открыть").color(theme::MINT),
                        &format!("Открыть вложение {}", att.name),
                    ) {
                        ui.ctx().open_url(egui::OpenUrl { url, new_tab: true });
                    }
                });
            });
        }
    }
    pub(crate) fn wiki_tree_loaded(&mut self, ui: &mut egui::Ui, ctx: WikiCtx, prefix: &str) {
        let st = self.wiki_state(ctx);
        let mut slugs = st.slugs.clone();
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
                // #2525: ширина контента = ширина вьюпорта скролла, иначе
                // длинные заголовки без переноса распирают карточку дерева
                // на весь контейнер и выталкивают документ за экран.
                ui.set_width(ui.available_width());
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

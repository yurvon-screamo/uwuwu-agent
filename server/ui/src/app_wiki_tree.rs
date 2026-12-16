//! Дерево «Структура» вики (#2414).
use super::app::App;
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use egui::RichText;
use std::collections::BTreeSet;
/// Базовый отступ дерева от края панели (ступени шкалы нет: 12px, #2654 S6).
pub(crate) const TREE_BASE_INDENT: f32 = 12.0;

pub(crate) struct TreeRender<'a> {
    pub(crate) active: Option<&'a str>,
    pub(crate) draft: Option<&'a str>,
    pub(crate) collapsed: &'a BTreeSet<String>,
    pub(crate) active_body: Option<&'a str>,
}
#[derive(Default)]
pub(crate) struct TreeOut {
    pub(crate) opened: Option<String>,
    pub(crate) toggled: Option<String>,
    pub(crate) new_in: Option<String>,
}
impl App {
    pub(crate) fn wiki_tree_pane(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        let prefix = ctx.prefix(&self.project.clone());
        ui.horizontal(|ui| {
            // Горизонтальные поля панели с нулевым margin (#2654 S6):
            // шапка дерева держит px-4 от краёв панели.
            ui.add_space(theme::SPACE_16);
            ui.label(
                RichText::new("СТРУКТУРА")
                    .monospace()
                    .size(theme::TEXT_12)
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(theme::SPACE_16);
                if widgets::text_button_named(
                    ui,
                    RichText::new("+").color(theme::MINT),
                    "Новый документ",
                ) {
                    self.wiki_new_doc(ctx, &prefix, &prefix);
                }
            });
        });
        ui.separator();
        let st = self.wiki_state(ctx);
        let load_kind = if st.slugs.is_loading() {
            0
        } else if st.slugs.error().is_some() {
            1
        } else {
            2
        };
        match load_kind {
            0 => {
                ui.horizontal(|ui| {
                    ui.add_space(theme::SPACE_16);
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                });
            }
            // Load-ошибка дерева — баннер под топбаром (C3 #2508).
            1 => {}
            _ => {
                if st.slugs.get().is_some_and(Vec::is_empty) && st.editing.is_none() {
                    ui.horizontal(|ui| {
                        ui.add_space(theme::SPACE_16);
                        ui.label(RichText::new("Документов пока нет").color(theme::TEXT_DIM));
                    });
                    return;
                }
                self.wiki_tree_loaded(ui, ctx, &prefix);
            }
        }
    }
    pub(crate) fn wiki_tree_node(
        &self,
        ui: &mut egui::Ui,
        node: &crate::wiki::TreeNode,
        depth: usize,
        render: &TreeRender,
        out: &mut TreeOut,
    ) {
        if node.slug.is_none() {
            self.wiki_tree_folder_row(ui, node, depth, render, out);
            if !render.collapsed.contains(&node.path) {
                for child in &node.children {
                    self.wiki_tree_node(ui, child, depth + 1, render, out);
                }
            }
        } else {
            self.wiki_tree_file_row(ui, node, depth, render, out);
        }
    }
}

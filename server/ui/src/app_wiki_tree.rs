//! Дерево «Структура» вики (#2414): папки/файлы префикса, плюс
//! нового документа в шапке и у папки, вложения открытого документа.

use super::app::App;
use super::app_wiki::WikiCtx;
use crate::theme;
use crate::widgets;
use crate::wiki::{normalize_path, tree_from_slugs, WikiLoad};
use egui::RichText;
use std::collections::BTreeSet;

impl App {
    pub(crate) fn wiki_tree_pane(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        let prefix = ctx.prefix(&self.project.clone());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Структура")
                    .size(15.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
        match &st.load {
            WikiLoad::Loading => {
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            WikiLoad::Failed(e) => {
                ui.label(RichText::new(crate::api::wiki_error_text(e)).color(theme::ERROR));
                if widgets::ghost_button(ui, "Повторить") {
                    self.ensure_wiki_loaded(ctx, true);
                }
            }
            WikiLoad::Loaded => {
                if st.slugs.is_empty() && st.editing.is_none() {
                    ui.label(RichText::new("Документов пока нет").color(theme::TEXT_DIM));
                    return;
                }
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
                let nodes = tree_from_slugs(&slugs, &prefix);
                let mut opened: Option<String> = None;
                let mut toggled: Option<String> = None;
                let mut new_in: Option<String> = None;
                egui::ScrollArea::vertical()
                    .id_salt(format!("wiki_tree_{ctx:?}"))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for node in &nodes {
                            self.wiki_tree_node(
                                ui,
                                node,
                                0,
                                active.as_deref(),
                                draft.as_deref(),
                                &collapsed,
                                doc_body.as_deref(),
                                &mut opened,
                                &mut toggled,
                                &mut new_in,
                            );
                        }
                    });
                if let Some(folder) = toggled {
                    let st = self.wiki_state_mut(ctx);
                    if st.collapsed.contains(&folder) {
                        st.collapsed.remove(&folder);
                    } else {
                        st.collapsed.insert(folder);
                    }
                }
                if let Some(slug) = opened {
                    self.open_wiki_doc(ctx, slug);
                }
                if let Some(folder) = new_in {
                    self.wiki_new_doc(ctx, &folder, &prefix);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn wiki_tree_node(
        &self,
        ui: &mut egui::Ui,
        node: &crate::wiki::TreeNode,
        depth: usize,
        active: Option<&str>,
        draft: Option<&str>,
        collapsed: &BTreeSet<String>,
        active_body: Option<&str>,
        opened: &mut Option<String>,
        toggled: &mut Option<String>,
        new_in: &mut Option<String>,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 14.0);
            if node.slug.is_none() {
                let mark = if collapsed.contains(&node.path) {
                    "▸"
                } else {
                    "▾"
                };
                if widgets::text_button_named(
                    ui,
                    RichText::new(mark).color(theme::TEXT_DIM),
                    &format!("Папка {}", node.name),
                ) {
                    *toggled = Some(node.path.clone());
                }
                ui.label(RichText::new(&node.name).color(theme::TEXT_DIM));
                if widgets::text_button_named(
                    ui,
                    RichText::new("+").color(theme::MINT),
                    &format!("Новый документ в папке {}", node.name),
                ) {
                    *new_in = Some(node.path.clone());
                }
            } else {
                let slug = node.slug.as_deref().expect("file node");
                let is_active = active == Some(slug) || draft == Some(slug);
                let label = RichText::new(&node.name).color(if is_active {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                });
                let btn = egui::Button::new(label)
                    .fill(if is_active {
                        theme::SURFACE_HIGHEST
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(egui::CornerRadius::ZERO);
                if ui.add(btn).clicked() && !is_active {
                    *opened = Some(slug.to_string());
                }
                // Подстроки вложений открытого документа — под его строкой
                // (тело известно только для загруженного документа).
            }
        });
        if let (Some(slug), Some(body)) = (node.slug.as_deref(), active_body) {
            if active == Some(slug) {
                for att in crate::wiki_links::derived_attachments(body) {
                    ui.horizontal(|ui| {
                        ui.add_space((depth as f32 + 1.0) * 14.0);
                        ui.label(
                            RichText::new(format!("· {}", att.name))
                                .size(12.0)
                                .color(theme::TEXT_DIM),
                        );
                    });
                }
            }
        }
        if node.slug.is_none() && !collapsed.contains(&node.path) {
            for child in &node.children {
                self.wiki_tree_node(
                    ui,
                    child,
                    depth + 1,
                    active,
                    draft,
                    collapsed,
                    active_body,
                    opened,
                    toggled,
                    new_in,
                );
            }
        }
    }
}

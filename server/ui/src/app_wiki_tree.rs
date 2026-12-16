//! Дерево «Структура» вики (#2414).
use super::app::App;
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use egui::RichText;
use std::collections::BTreeSet;
/// Базовый отступ дерева от края панели (ступени шкалы нет: 12px, #2654 S6).
const TREE_BASE_INDENT: f32 = 12.0;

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

    fn wiki_tree_folder_row(
        &self,
        ui: &mut egui::Ui,
        node: &crate::wiki::TreeNode,
        depth: usize,
        render: &TreeRender,
        out: &mut TreeOut,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(TREE_BASE_INDENT + depth as f32 * 14.0);
            let expanded = !render.collapsed.contains(&node.path);
            if crate::icons::chevron_button(ui, expanded, &format!("Папка {}", node.name)) {
                out.toggled = Some(node.path.clone());
            }
            crate::icons::folder_icon(ui, 16.0);
            widgets::wrap_label(
                ui,
                RichText::new(&node.name)
                    .size(theme::TEXT_12)
                    .color(theme::TEXT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(theme::SPACE_12);
                if widgets::text_button_named(
                    ui,
                    RichText::new("+").color(theme::MINT),
                    &format!("Новый документ в папке {}", node.name),
                ) {
                    out.new_in = Some(node.path.clone());
                }
            });
        });
    }

    fn wiki_tree_file_row(
        &self,
        ui: &mut egui::Ui,
        node: &crate::wiki::TreeNode,
        depth: usize,
        render: &TreeRender,
        out: &mut TreeOut,
    ) {
        let slug = node.slug.as_deref().expect("file node");
        let is_active = render.active == Some(slug) || render.draft == Some(slug);
        // Фон активной строки — тонировка bg-primary/10 эталона
        // (#2531 S7); полоса рисуется по левому краю ПАНЕЛИ после
        // замера строки (rect отклика фрейма).
        let fill = if is_active {
            theme::alpha(theme::MINT, 26)
        } else {
            egui::Color32::TRANSPARENT
        };
        let frame = egui::Frame::new()
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
            // Компактная строка эталона (#2654 S6): поля 12×2,
            // pitch ~24px вместо раздутых ~40px стека.
            .inner_margin(theme::inset(theme::SPACE_12, theme::SPACE_2))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 14.0);
                    crate::icons::file_icon(ui, 15.0);
                    let label =
                        RichText::new(&node.name)
                            .size(theme::TEXT_12)
                            .color(if is_active {
                                theme::TEXT
                            } else {
                                theme::TEXT_DIM
                            });
                    // #2525: врап законопротивно Button — иначе длинные заголовки
                    // задают естественную ширину скролла и распирают сайдбар.
                    let resp = ui.add(
                        egui::Label::new(label)
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .sense(egui::Sense::click()),
                    );
                    let clicked = resp.clicked();
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if clicked && !is_active {
                        out.opened = Some(slug.to_string());
                    }
                });
            });
        if is_active {
            // Светящаяся мятная полоса по левому краю строки.
            let r = frame.response.rect;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(r.min, egui::vec2(5.0, r.height())),
                egui::CornerRadius::same(theme::RADIUS_MARK),
                theme::alpha(theme::MINT, 70),
            );
            ui.painter().rect_filled(
                egui::Rect::from_min_size(r.min, egui::vec2(2.0, r.height())),
                egui::CornerRadius::ZERO,
                theme::MINT,
            );
        }
        // Подстроки вложений открытого документа — под его строкой
        // (тело известно только для загруженного документа): цветные
        // иконки типов вместо серых точек (#2531 S7).
        if render.active == Some(slug) {
            if let Some(body) = render.active_body {
                for att in crate::wiki_links::derived_attachments(body) {
                    ui.horizontal(|ui| {
                        ui.add_space((depth as f32 + 1.0) * 14.0 + 16.0);
                        if att.image {
                            crate::icons::image_icon(ui, 13.0, theme::MINT);
                        } else {
                            crate::icons::clip_icon(ui, 13.0, theme::SKY);
                        }
                        widgets::wrap_label(
                            ui,
                            RichText::new(att.name.clone())
                                .size(theme::TEXT_12)
                                .color(theme::TEXT_DIM),
                        );
                    });
                }
            }
        }
    }
}

//! Просмотр документа вики (#2414): шапка, markdown-тело,
//! блок производных «Вложений».

use super::app::App;
use super::app_wiki::WikiCtx;
use crate::theme;
use crate::widgets;
use egui::RichText;

impl App {
    fn wiki_header_actions(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        if widgets::text_button_named(
            ui,
            RichText::new("Удалить").color(theme::ERROR),
            "Удалить документ",
        ) {
            self.wiki_state_mut(ctx).confirm_delete = true;
        }
        if widgets::text_button_named(
            ui,
            RichText::new("Изменить").color(theme::MINT),
            "Редактировать документ",
        ) {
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
                    self.api.spawn_wiki_doc(self.tx(), slug);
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
        // Шапка просмотра по моку: путь · обновлён <дата из DTO> (Low-2);
        // на узкой ширине действия — отдельной строкой, без наезда.
        let head = if doc.updated.is_empty() {
            doc.slug.clone()
        } else {
            format!("{} · обновлён {}", doc.slug, doc.updated)
        };
        let narrow = ui.available_width() < 620.0;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(head)
                    .size(12.0)
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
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
            ui.label(RichText::new("Пустой документ").color(theme::TEXT_DIM));
        } else {
            widgets::markdown(ui, &mut self.commonmark, &doc.body);
        }
        let atts = crate::wiki_links::derived_attachments(&doc.body);
        if !atts.is_empty() {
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
                    ui.label(RichText::new(&att.name).color(theme::TEXT));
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
    }

    /// Подтверждения вики единым хромом модалок (`modals.rs` зовёт).
    pub(crate) fn wiki_modals(&mut self, ctx: &egui::Context) {
        for c in [WikiCtx::Docs, WikiCtx::Experience] {
            self.wiki_delete_modal(ctx, c);
            self.wiki_discard_modal(ctx, c);
        }
    }

    fn wiki_delete_modal(&mut self, ectx: &egui::Context, ctx: WikiCtx) {
        let open = self.wiki_state(ctx).confirm_delete;
        if !open {
            return;
        }
        let slug = self
            .wiki_state(ctx)
            .doc
            .as_ref()
            .map(|d| d.slug.clone())
            .unwrap_or_default();
        let mut is_open = true;
        let outcome = widgets::modal_window(
            ectx,
            "Удалить документ",
            &mut is_open,
            440.0,
            |ui, _out| {
                ui.label(
                    RichText::new(format!(
                        "Документ «{slug}» будет удалён. Перед удалением снимется резервная копия."
                    ))
                    .color(theme::TEXT),
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Удалить",
                        primary_name: Some("Подтвердить удаление"),
                        primary_enabled: true,
                        danger_primary: true,
                    },
                    |_ui| {},
                );
            },
        );
        if outcome.primary {
            let sha = self
                .wiki_state(ctx)
                .doc
                .as_ref()
                .map(|d| d.blob_sha.clone())
                .unwrap_or_default();
            self.wiki_state_mut(ctx).confirm_delete = false;
            if !slug.is_empty() {
                self.api.spawn_wiki_delete(self.tx(), slug, sha);
            }
        } else if outcome.cancel || !is_open {
            self.wiki_state_mut(ctx).confirm_delete = false;
        }
        let _ = ctx;
    }

    fn wiki_discard_modal(&mut self, ectx: &egui::Context, ctx: WikiCtx) {
        let pending = self.wiki_state(ctx).pending_switch.clone();
        let Some(slug) = pending else { return };
        let mut is_open = true;
        let outcome = widgets::modal_window(
            ectx,
            "Несохранённые изменения",
            &mut is_open,
            440.0,
            |ui, _out| {
                ui.label(
                    RichText::new(
                        "В форме есть несохранённые изменения. Сбросить черновик и продолжить?",
                    )
                    .color(theme::TEXT),
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сбросить",
                        primary_name: Some("Сбросить черновик"),
                        primary_enabled: true,
                        danger_primary: true,
                    },
                    |_ui| {},
                );
            },
        );
        if outcome.primary {
            let st = self.wiki_state_mut(ctx);
            st.editing = None;
            st.pending_switch = None;
            if !slug.is_empty() {
                self.open_wiki_doc(ctx, slug);
            }
        } else if outcome.cancel || !is_open {
            self.wiki_state_mut(ctx).pending_switch = None;
        }
    }
}

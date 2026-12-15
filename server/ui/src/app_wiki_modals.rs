//! Подтверждения вики (#2414) единым хромом модалок: удаление
//! документа и сброс несохранённого черновика.

use super::app::App;
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use egui::RichText;

impl App {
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
                        danger_outline: false,
                        show_cancel: true,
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
                self.api.spawn_wiki_delete(
                    self.tx(),
                    ctx,
                    ctx.prefix(&self.project.clone()),
                    slug,
                    sha,
                );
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
                        danger_outline: false,
                        show_cancel: true,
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

//! Вики-экраны (#2414): состояния загрузки, дерево «Структура»,
//! открытие документов; форма и подтверждения — `app_wiki_edit`.

use super::app::{App, Screen};
use crate::wiki::{normalize_path, WikiLoad, WikiState};

/// Контекст вики для выбора состояния App.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WikiCtx {
    Docs,
    Experience,
}

impl WikiCtx {
    pub(crate) fn prefix(self, project: &str) -> String {
        match self {
            WikiCtx::Docs => format!("Projects/{project}"),
            WikiCtx::Experience => "Experience".to_string(),
        }
    }
}

impl App {
    pub(crate) fn wiki_state(&self, ctx: WikiCtx) -> &WikiState {
        match ctx {
            WikiCtx::Docs => &self.wiki_docs,
            WikiCtx::Experience => &self.wiki_exp,
        }
    }
    pub(crate) fn wiki_state_mut(&mut self, ctx: WikiCtx) -> &mut WikiState {
        match ctx {
            WikiCtx::Docs => &mut self.wiki_docs,
            WikiCtx::Experience => &mut self.wiki_exp,
        }
    }
    /// Какой контекст сейчас на экране (для исходов канальных Msg):
    /// экран Опыта приоритетнее вкладки, иначе Документация.
    pub(crate) fn active_wiki_ctx(&self) -> WikiCtx {
        if self.screen == Screen::Experience {
            WikiCtx::Experience
        } else {
            WikiCtx::Docs
        }
    }

    /// Загрузка списка префикса контекста, если ключ изменился или
    /// список пустой-с нуля; `force` — перечитание после мутации.
    pub(crate) fn ensure_wiki_loaded(&mut self, ctx: WikiCtx, force: bool) {
        let prefix = ctx.prefix(&self.project.clone());
        let st = self.wiki_state_mut(ctx);
        if st.list_in_flight && !force {
            return;
        }
        // Ошибка загрузки липкая: повтор — только явный (force по «Повторить»),
        // иначе Failed каждый кадр перезапрашивался бы в Loading.
        if !force && st.context_key == prefix && st.load != WikiLoad::Loading {
            return;
        }
        if st.context_key != prefix {
            *st = WikiState::default();
            st.context_key = prefix.clone();
        }
        st.load = WikiLoad::Loading;
        st.list_in_flight = true;
        self.api.spawn_wiki_list(self.tx(), prefix);
    }

    pub(crate) fn refresh_wiki_after_mutation(&mut self, ctx: WikiCtx, pending: Option<String>) {
        self.wiki_state_mut(ctx).pending_open = pending;
        self.wiki_state_mut(ctx).editing = None;
        self.ensure_wiki_loaded(ctx, true);
    }

    pub(crate) fn open_wiki_doc(&mut self, ctx: WikiCtx, slug: String) {
        {
            let st = self.wiki_state_mut(ctx);
            // Грязный черновик: сначала подтверждение сброса (модалка).
            if let (Some(edit), Some(doc)) = (&st.editing, &st.doc) {
                if edit.dirty_vs(doc) && normalize_path(&edit.path) != slug {
                    st.pending_switch = Some(slug);
                    return;
                }
            }
            st.editing = None;
            st.active = Some(slug.clone());
            st.doc_loading = true;
            st.doc_error = None;
        }
        self.api.spawn_wiki_doc(self.tx(), slug);
    }

    pub(crate) fn wiki_docs_view(&mut self, ui: &mut egui::Ui) {
        self.ensure_wiki_loaded(WikiCtx::Docs, false);
        self.wiki_browser(ui, WikiCtx::Docs);
    }

    pub(crate) fn experience_view(&mut self, ui: &mut egui::Ui) {
        self.ensure_wiki_loaded(WikiCtx::Experience, false);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| self.wiki_browser(ui, WikiCtx::Experience));
    }

    /// Общий браузер контекста: десктоп — SidePanel дерева, узкая
    /// ширина (<620, точка доски app.rs) — стек дерева над просмотром.
    pub(crate) fn wiki_browser(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        if ui.available_width() < 620.0 {
            egui::CentralPanel::default().show(ui, |ui| {
                let tree_h = (ui.available_height() * 0.35).max(120.0);
                let w = ui.available_width();
                ui.allocate_ui(egui::vec2(w, tree_h), |ui| {
                    self.wiki_tree_pane(ui, ctx);
                });
                ui.separator();
                self.wiki_main_pane(ui, ctx);
            });
        } else {
            egui::Panel::left("wiki_tree")
                .default_size(280.0)
                .show(ui, |ui| self.wiki_tree_pane(ui, ctx));
            egui::CentralPanel::default().show(ui, |ui| self.wiki_main_pane(ui, ctx));
        }
    }
}

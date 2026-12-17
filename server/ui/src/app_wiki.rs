//! Вики-экраны (#2414): состояния загрузки, дерево «Структура»,
//! открытие документов; форма и подтверждения — `app_wiki_edit`.

use super::app::App;
use crate::doc_browser::{DocBrowser, DocPane, WIKI_LIST};
use crate::page::PageHead;
use crate::wiki::{normalize_path, WikiCtx, WikiState};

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
        if !force && st.context_key == prefix && !st.slugs.is_loading() {
            return;
        }
        if st.context_key != prefix {
            *st = WikiState::default();
            st.context_key = prefix.clone();
        }
        st.slugs = crate::load::Load::Loading;
        st.list_in_flight = true;
        self.api.spawn_wiki_list(self.tx(), ctx, prefix);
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
        self.api
            .spawn_wiki_doc(self.tx(), ctx, ctx.prefix(&self.project.clone()), slug);
    }

    pub(crate) fn wiki_docs_view(&mut self, ui: &mut egui::Ui) {
        self.ensure_wiki_loaded(WikiCtx::Docs, false);
        self.wiki_browser(ui, WikiCtx::Docs);
    }

    pub(crate) fn experience_view(&mut self, ui: &mut egui::Ui) {
        self.ensure_wiki_loaded(WikiCtx::Experience, false);
        self.wiki_browser(ui, WikiCtx::Experience);
    }

    /// Общий браузер контекста (S9 #2508): каркас страницы из `page`
    /// (колонка по центру, шапка страницы), ниже — дерево и документ
    /// карточками на всю оставшуюся высоту (скроллы — у панелей, своего
    /// страничного скролла нет). Телефонная ширина — стек карточек.
    pub(crate) fn wiki_browser(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                let stacked = crate::page::is_mobile(ui.available_width());
                let title = match ctx {
                    WikiCtx::Docs => "Документация",
                    WikiCtx::Experience => "Опыт",
                };
                crate::page::column(ui, |ui| {
                    crate::page::page_header(
                        ui,
                        PageHead {
                            title,
                            glitch: true,
                            count_text: None,
                            count_chip_zero: false,
                            action: None,
                            eyebrow: None,
                            separator: true,
                            inline_action_mobile: false,
                            action_mobile_hidden: false,
                        },
                    );
                    let w = ui.available_width();
                    let h = ui.available_height();
                    DocBrowser::new(WIKI_LIST).show(ui, stacked, w, h, |ui, pane| match pane {
                        DocPane::List => self.wiki_tree_pane(ui, ctx),
                        DocPane::Read => self.wiki_main_pane(ui, ctx),
                    });
                });
            });
    }
}

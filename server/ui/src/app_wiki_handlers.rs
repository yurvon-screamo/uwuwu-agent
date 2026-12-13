//! Исходы канальных ответов вики (#2414): список, документ,
//! сохранение (включая половинчатое перемещение), удаление.

use super::app::App;
use super::app_wiki::WikiCtx;
use crate::wiki::WikiLoad;

impl App {
    pub(crate) fn on_wiki_list(&mut self, r: Result<Vec<String>, String>) {
        let ctx = self.active_wiki_ctx();
        let other = match ctx {
            WikiCtx::Docs => WikiCtx::Experience,
            WikiCtx::Experience => WikiCtx::Docs,
        };
        // Список чужого контекста применим и там: вопрос только в
        // ленивой загрузке при входе. Канал не несёт ключ префикса —
        // применяем к активному; второй контекст перечитается при входе
        // (ensure по context_key), рассинхрона не остаётся.
        let _ = other;
        match r {
            Ok(slugs) => {
                let st = self.wiki_state_mut(ctx);
                st.list_in_flight = false;
                st.load = WikiLoad::Loaded;
                st.slugs = slugs;
                let pending = st.pending_open.take();
                let first = pending
                    .filter(|p| st.slugs.contains(p))
                    .or_else(|| st.slugs.first().cloned());
                let needs_open = first.as_ref().is_some_and(|slug| {
                    st.active.as_deref() != Some(slug.as_str()) || st.doc.is_none()
                });
                let to_open = needs_open.then(|| first.clone()).flatten();
                if let Some(slug) = to_open {
                    st.active = Some(slug.clone());
                    st.doc_loading = true;
                    self.api.spawn_wiki_doc(self.tx(), slug);
                    return;
                } else if first.is_none() {
                    st.active = None;
                    st.doc = None;
                }
            }
            Err(e) => {
                if self.on_done_error(e.clone()).is_none() {
                    return;
                }
                let st = self.wiki_state_mut(ctx);
                st.list_in_flight = false;
                st.load = WikiLoad::Failed(e);
            }
        }
    }

    pub(crate) fn on_wiki_doc(&mut self, r: Result<crate::wiki::WikiDoc, String>) {
        let ctx = self.active_wiki_ctx();
        match r {
            Ok(doc) => {
                let st = self.wiki_state_mut(ctx);
                st.doc_loading = false;
                st.doc_error = None;
                st.active = Some(doc.slug.clone());
                st.doc = Some(doc);
            }
            Err(e) => {
                if self.on_done_error(e.clone()).is_none() {
                    return;
                }
                let st = self.wiki_state_mut(ctx);
                st.doc_loading = false;
                st.doc_error = Some(crate::api::wiki_error_text(&e));
            }
        }
    }

    pub(crate) fn on_wiki_saved(&mut self, r: Result<crate::api::WikiSaveOutcome, String>) {
        let ctx = self.active_wiki_ctx();
        match r {
            Ok(out) => {
                self.status_line = match out.warning {
                    Some(w) => format!("Внимание: {w}"),
                    None => "Готово".into(),
                };
                self.refresh_wiki_after_mutation(ctx, Some(out.slug));
            }
            Err(e) => {
                if self.on_done_error(e.clone()).is_none() {
                    return;
                }
                let text = crate::api::wiki_error_text(&e);
                let st = self.wiki_state_mut(ctx);
                if let Some(edit) = &mut st.editing {
                    edit.saving = false;
                    edit.error = Some(text);
                }
                // Перечитание под формой — после отмены владелец видит свежее.
                if let Some(slug) = st.active.clone() {
                    self.api.spawn_wiki_doc(self.tx(), slug);
                }
            }
        }
    }

    pub(crate) fn on_wiki_deleted(&mut self, r: Result<String, String>) {
        let ctx = self.active_wiki_ctx();
        match r {
            Ok(slug) => {
                self.status_line = "Готово".into();
                let st = self.wiki_state_mut(ctx);
                if st.active.as_deref() == Some(slug.as_str()) {
                    st.doc = None;
                }
                self.refresh_wiki_after_mutation(ctx, None);
            }
            Err(e) => {
                if self.on_done_error(e.clone()).is_none() {
                    return;
                }
                self.status_line = format!("Ошибка: {}", crate::api::wiki_error_text(&e));
                self.ensure_wiki_loaded(ctx, true);
                if let Some(slug) = self.wiki_state(ctx).active.clone() {
                    self.api.spawn_wiki_doc(self.tx(), slug);
                }
            }
        }
    }
}

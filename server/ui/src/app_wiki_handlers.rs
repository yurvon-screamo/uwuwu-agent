//! Исходы канальных ответов вики (#2414): список, документ,
//! сохранение (включая половинчатое перемещение), удаление.
//! Каждый ответ несёт тег контекста и префикса запроса (ревью
//! Common-1): применяется только к совпадающему состоянию, ответ
//! чужого контекста или прежнего проекта молча отбрасывается.

use super::app::App;
use crate::wiki::WikiCtx;
use crate::wiki::WikiLoad;

impl App {
    /// Тег ответа совпадает с состоянием контекста: префикс равен
    /// загружаемому ключу. Устаревший ответ не трогает флаги нового
    /// запроса того же контекста.
    fn wiki_tag_current(&self, ctx: WikiCtx, prefix: &str) -> bool {
        self.wiki_state(ctx).context_key == prefix
    }

    /// 401 любого вики-запроса — живой контур куки: центральный вход
    /// на экран логина независимо от тега.
    fn wiki_401_consumed(&mut self, e: &str) -> bool {
        e.starts_with("HTTP 401") && self.on_done_error(e.to_string()).is_none()
    }

    pub(crate) fn on_wiki_list(
        &mut self,
        ctx: WikiCtx,
        prefix: String,
        r: Result<Vec<String>, String>,
    ) {
        match r {
            Ok(slugs) => {
                if !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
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
                    self.api.spawn_wiki_doc(self.tx(), ctx, prefix, slug);
                } else if first.is_none() {
                    st.active = None;
                    st.doc = None;
                }
            }
            Err(e) => {
                if self.wiki_401_consumed(&e) || !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                let st = self.wiki_state_mut(ctx);
                st.list_in_flight = false;
                st.load = WikiLoad::Failed(e);
            }
        }
    }

    pub(crate) fn on_wiki_doc(
        &mut self,
        ctx: WikiCtx,
        prefix: String,
        slug: String,
        r: Result<crate::wiki::WikiDoc, String>,
    ) {
        match r {
            Ok(doc) => {
                if !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                let st = self.wiki_state_mut(ctx);
                if st.active.as_deref() != Some(slug.as_str()) {
                    return;
                }
                st.doc_loading = false;
                st.doc_error = None;
                st.doc = Some(doc);
            }
            Err(e) => {
                if self.wiki_401_consumed(&e) || !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                let st = self.wiki_state_mut(ctx);
                if st.active.as_deref() != Some(slug.as_str()) {
                    return;
                }
                st.doc_loading = false;
                st.doc_error = Some(crate::api::wiki_error_text(&e));
            }
        }
    }

    pub(crate) fn on_wiki_saved(
        &mut self,
        ctx: WikiCtx,
        prefix: String,
        r: Result<crate::api::WikiSaveOutcome, String>,
    ) {
        match r {
            Ok(out) => {
                if !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                self.status_line = match out.warning {
                    Some(w) => format!("Внимание: {w}"),
                    None => "Готово".into(),
                };
                self.refresh_wiki_after_mutation(ctx, Some(out.slug));
            }
            Err(e) => {
                if self.wiki_401_consumed(&e) || !self.wiki_tag_current(ctx, &prefix) {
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
                    self.api.spawn_wiki_doc(self.tx(), ctx, prefix, slug);
                }
            }
        }
    }

    pub(crate) fn on_wiki_deleted(
        &mut self,
        ctx: WikiCtx,
        prefix: String,
        r: Result<String, String>,
    ) {
        match r {
            Ok(slug) => {
                if !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                self.status_line = "Готово".into();
                let st = self.wiki_state_mut(ctx);
                if st.active.as_deref() == Some(slug.as_str()) {
                    st.doc = None;
                }
                self.refresh_wiki_after_mutation(ctx, None);
            }
            Err(e) => {
                if self.wiki_401_consumed(&e) || !self.wiki_tag_current(ctx, &prefix) {
                    return;
                }
                self.status_line = format!("Ошибка: {}", crate::api::wiki_error_text(&e));
                self.ensure_wiki_loaded(ctx, true);
                if let Some(slug) = self.wiki_state(ctx).active.clone() {
                    self.api.spawn_wiki_doc(self.tx(), ctx, prefix, slug);
                }
            }
        }
    }
}

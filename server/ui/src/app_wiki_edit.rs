//! Главная панель вики (#2414): просмотр с блоком «Вложения»,
//! инлайн-форма правки/создания, подтверждения chrome `modals`.

use super::app::App;
use crate::button::Btn;
use crate::fields::{text_field, TextFieldCfg};
use crate::theme;
use crate::widgets;
use crate::wiki::WikiCtx;
use crate::wiki::{candidate_slug, normalize_path, WikiEdit};
use egui::RichText;
use std::collections::BTreeSet;

impl App {
    pub(crate) fn wiki_new_doc(&mut self, ctx: WikiCtx, folder: &str, prefix: &str) {
        let taken: BTreeSet<String> = self
            .wiki_state(ctx)
            .slugs
            .get()
            .map(|slugs| slugs.iter().cloned().collect())
            .unwrap_or_default();
        // Папка — полный слаг папки дерева; корень — сам префикс.
        let rel = folder
            .strip_prefix(prefix)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or("");
        let folder_full = if rel.is_empty() {
            prefix.to_string()
        } else {
            format!("{prefix}/{rel}")
        };
        let full = candidate_slug(&taken, &folder_full, "новый-документ");
        let st = self.wiki_state_mut(ctx);
        st.active = None;
        // Просмотр не должен показывать прежний документ под черновиком.
        st.doc = None;
        st.editing = Some(WikiEdit {
            // Заголовок эталона нового документа (#2531 S7).
            title: "Новый документ".into(),
            path: full,
            body: String::new(),
            expected_sha: None,
            move_from: None,
            is_new: true,
            viewing_new: true,
            attach: Default::default(),
            error: None,
            saving: false,
        });
    }

    pub(crate) fn wiki_start_edit(&mut self, ctx: WikiCtx) {
        let st = self.wiki_state_mut(ctx);
        let Some(doc) = st.doc.clone() else { return };
        st.editing = Some(WikiEdit {
            title: doc.title.clone(),
            path: doc.slug.clone(),
            body: doc.body.clone(),
            expected_sha: Some(doc.blob_sha.clone()),
            move_from: Some(doc.slug.clone()),
            is_new: false,
            viewing_new: false,
            attach: Default::default(),
            error: None,
            saving: false,
        });
    }

    pub(crate) fn wiki_main_pane(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        let editing = self.wiki_state(ctx).editing.as_ref().map(|e| e.viewing_new);
        let viewing_new = editing.unwrap_or(false);
        egui::ScrollArea::vertical()
            .id_salt(format!("wiki_main_{ctx:?}"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if viewing_new {
                    self.wiki_new_empty_view(ui, ctx);
                } else if editing.is_some() {
                    self.wiki_edit_form(ui, ctx);
                } else {
                    self.wiki_viewer(ui, ctx);
                }
            });
    }

    /// Просмотр пустого нового документа эталона (#2531 S7):
    /// относительный путь и заголовок, под ними курсивный
    /// «Пустой документ»; карандаш открывает форму, корзина
    /// отменяет черновик.
    fn wiki_new_empty_view(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        let (path, title) = {
            let st = self.wiki_state(ctx);
            let Some(edit) = &st.editing else { return };
            (edit.path.clone(), edit.title.clone())
        };
        let prefix = ctx.prefix(&self.project.clone());
        let rel_path = path
            .strip_prefix(&format!("{prefix}/"))
            .unwrap_or(&path)
            .to_string();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(rel_path)
                    .size(theme::TEXT_12)
                    .monospace()
                    .color(theme::MINT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (edit_clicked, delete_clicked) =
                    widgets::icon_actions(ui, "Редактировать документ", "Удалить документ", true);
                if edit_clicked {
                    if let Some(e) = self.wiki_state_mut(ctx).editing.as_mut() {
                        e.viewing_new = false;
                    }
                } else if delete_clicked {
                    self.wiki_state_mut(ctx).editing = None;
                }
            });
        });
        ui.add_space(theme::SPACE_10);
        ui.label(theme::heading(&title, theme::TEXT_24, theme::TEXT));
        ui.separator();
        ui.add_space(theme::SPACE_12);
        ui.label(
            RichText::new("Пустой документ")
                .italics()
                .color(theme::TEXT_DIM),
        );
    }

    fn wiki_edit_form(&mut self, ui: &mut egui::Ui, ctx: WikiCtx) {
        // Поля вынимаются из состояния до рендера вложенных виджетов.
        let Some(mut edit) = self.wiki_state_mut(ctx).editing.take() else {
            return;
        };
        let can_save = !edit.title.trim().is_empty() && !edit.attach.is_busy() && !edit.saving;
        // Заголовок и путь — в две колонки, лишних подписей нет (S9 #2508).
        // Поле «Путь» показывает относительный путь контекста
        // (#2531 S7): внутренний префикс Projects/… сборке мока
        // не принадлежит; сохранение возвращает полный слаг.
        let prefix = ctx.prefix(&self.project.clone());
        let mut rel_path = edit
            .path
            .strip_prefix(&format!("{prefix}/"))
            .unwrap_or(&edit.path)
            .to_string();
        ui.columns(2, |cols| {
            text_field(
                &mut cols[0],
                TextFieldCfg {
                    label: "Заголовок",
                    mono: false,
                    enabled: true,
                    hint: "",
                },
                &mut edit.title,
            );
            text_field(
                &mut cols[1],
                TextFieldCfg {
                    label: "Путь",
                    mono: true,
                    enabled: true,
                    hint: "",
                },
                &mut rel_path,
            );
        });
        if !rel_path.is_empty() {
            edit.path = format!("{prefix}/{}", rel_path.trim_start_matches('/'));
        }
        // Лейбла «СОДЕРЖИМОЕ» у эталона нет (#2531 S7): доступное имя
        // поля — только дереву доступности.
        let resp = ui.add(
            egui::TextEdit::multiline(&mut edit.body)
                // Текст редактора эталона — моноширинный
                // (`font-label text-label-md`, #2654 S6).
                .font(egui::FontId::monospace(theme::TEXT_11))
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .hint_text("Содержимое документа..."),
        );
        let focused = resp.has_focus();
        resp.accessible_name("Содержимое");
        if focused {
            self.attach_focus = Some(ctx.attach_target());
        }
        self.wiki_edit_attachments(ui, ctx, &mut edit);
        if let Some(err) = &edit.error {
            ui.add_space(theme::SPACE_6);
            ui.label(RichText::new(err).color(theme::ERROR));
        }
        ui.add_space(theme::SPACE_12);
        let mut cancel = false;
        let mut save = false;
        // Отмена/Сохранить — в правом нижнем углу (S9 #2508).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if Btn::new("Сохранить")
                .enabled(can_save)
                .name("Сохранить документ")
                .show(ui)
            {
                save = true;
            }
            ui.add_space(theme::SPACE_8);
            if Btn::new("Отмена").ghost().show(ui) {
                cancel = true;
            }
        });
        self.wiki_state_mut(ctx).editing = Some(edit);
        if save {
            self.wiki_save(ctx);
        } else if cancel {
            self.wiki_cancel_edit(ctx);
        }
    }

    fn wiki_edit_attachments(&mut self, ui: &mut egui::Ui, ctx: WikiCtx, edit: &mut WikiEdit) {
        ui.add_space(theme::SPACE_10);
        ui.separator();
        // Шапка вложений (#2531 S7): кнопка прикрепления — у правого
        // края строки «ВЛОЖЕНИЯ» (скрепка + текст, как в эталоне).
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("ВЛОЖЕНИЯ")
                    .monospace()
                    .size(theme::TEXT_12)
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Btn-атом скрепки (#2654 S6): gap вместо пейтера
                // поверх текста с ведущими пробелами.
                let clicked = crate::button::Btn::new("Прикрепить файл или картинку")
                    .ghost()
                    .icon(crate::button::Icon::Attach)
                    .show(ui);
                if clicked {
                    self.attach_focus = Some(ctx.attach_target());
                    #[cfg(target_arch = "wasm32")]
                    crate::web_transport::open_file_picker(self.tx());
                }
            });
        });
        ui.add_space(theme::SPACE_6);
        for (_, name, _) in &edit.attach.uploading {
            ui.label(RichText::new(format!("загрузка: {name}")).color(theme::TEXT_DIM));
        }
        for (_, name, _, err) in &edit.attach.failed {
            ui.label(RichText::new(format!("{name}: {err}")).color(theme::ERROR));
        }
        let atts = crate::wiki_links::derived_attachments(&edit.body);
        let mut remove: Option<String> = None;
        for att in &atts {
            // Картинка эталона редактирования (#2654 S6): превью
            // во всю ширину (h-40) с крестиком снятия в футере;
            // прежняя строка с миниатюрой 280×180 слева расходилась.
            if att.image {
                let url = crate::attach::absolute_url(&att.url);
                if crate::widgets::framed_image_editable(ui, &att.name, &url, 160.0) {
                    remove = Some(att.snippet.clone());
                }
                continue;
            }
            // Карточка вложения с рамкой (S9 #2508).
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        egui::Frame::new()
                            .fill(theme::SURFACE_HIGH)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                            .inner_margin(theme::inset_all(theme::SPACE_6))
                            .show(ui, |ui| {
                                if att.image {
                                    let url = crate::attach::absolute_url(&att.url);
                                    ui.add(
                                        egui::Image::from_uri(url)
                                            .max_size(egui::vec2(280.0, 180.0))
                                            .maintain_aspect_ratio(true),
                                    );
                                } else {
                                    crate::icons::file_icon_colored(ui, 18.0, theme::SKY);
                                }
                            });
                        ui.label(RichText::new(&att.name).color(theme::TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::text_button_named(
                                ui,
                                RichText::new("×").color(theme::TEXT_DIM),
                                &format!("Снять вложение {}", att.name),
                            ) {
                                remove = Some(att.snippet.clone());
                            }
                        });
                    });
                });
            ui.add_space(theme::SPACE_6);
        }
        if atts.is_empty() {
            ui.label(RichText::new("Ничего не прикреплено").color(theme::TEXT_DIM));
        }
        // Кнопка вложения живёт в шапке строки «ВЛОЖЕНИЯ» выше (S7).
        if let Some(snippet) = remove {
            edit.body = crate::wiki_links::strip_snippet(&edit.body, &snippet);
        }
    }

    fn wiki_save(&mut self, ctx: WikiCtx) {
        let Some(edit) = self.wiki_state(ctx).editing.as_ref() else {
            return;
        };
        if edit.title.trim().is_empty() {
            self.wiki_state_mut(ctx)
                .editing
                .as_mut()
                .expect("editing")
                .error = Some("Укажите заголовок документа".into());
            return;
        }
        let path = normalize_path(&edit.path);
        let original = edit.move_from.clone();
        let mut body = serde_json::json!({ "title": edit.title, "body": edit.body });
        if let Some(sha) = &edit.expected_sha {
            body["expected_sha"] = serde_json::json!(sha);
        }
        // Перемещение: путь формы ушёл от исходного слага — серверу
        // нужен исходник (fm и снос старого идут там).
        if let Some(from) = &original {
            if !edit.is_new && path != *from {
                body["move_from"] = serde_json::json!(from);
            }
        }
        self.wiki_state_mut(ctx)
            .editing
            .as_mut()
            .expect("editing")
            .saving = true;
        self.api.spawn_wiki_save(
            self.tx(),
            ctx,
            ctx.prefix(&self.project.clone()),
            path,
            body,
        );
    }

    fn wiki_cancel_edit(&mut self, ctx: WikiCtx) {
        let st = self.wiki_state_mut(ctx);
        let dirty = match (&st.editing, &st.doc) {
            (Some(e), Some(d)) => e.dirty_vs(d),
            (Some(e), None) => !e.title.trim().is_empty() || !e.body.trim().is_empty(),
            _ => false,
        };
        if dirty {
            st.pending_switch = Some(String::new()); // маркер «сброса черновика»
            return;
        }
        st.editing = None;
    }
}

// Сиды инвентаря снимков (#2414, срез 5): детерминированные состояния
// без транспорта — те же поля, что ставит приход Msg. Только тестовый
// контур (фича `test-support`, остальное — `app_seeds`).
#[cfg(feature = "test-support")]
impl App {
    fn debug_wiki_seed(
        &mut self,
        ctx: WikiCtx,
        slugs: Vec<String>,
        doc: Option<crate::wiki::WikiDoc>,
    ) {
        let prefix = ctx.prefix(&self.project.clone());
        let st = self.wiki_state_mut(ctx);
        st.context_key = prefix;
        st.slugs = crate::load::Load::Done(slugs);
        if let Some(d) = &doc {
            st.active = Some(d.slug.clone());
        }
        st.doc = doc;
    }

    fn debug_wiki_doc() -> crate::wiki::WikiDoc {
        crate::wiki::WikiDoc {
            slug: "Projects/uwuwu/Guide/intro".into(),
            title: "Введение в контур".into(),
            updated: "13.12 10:20".into(),
            body: "# Введение\n\nПервый абзац проектного документа.\n\n![скрин.png](file://tests/fixtures/inline-photo.jpg)\n\n[отчёт](https://example.test/report.pdf)\n".into(),
            blob_sha: "seed-sha".into(),
        }
    }

    fn debug_wiki_slugs() -> Vec<String> {
        vec![
            "Projects/uwuwu/Guide/intro".into(),
            "Projects/uwuwu/Guide/start".into(),
            "Projects/uwuwu/Alpha".into(),
            "Projects/uwuwu/zeta".into(),
        ]
    }

    /// Сид чтения Документации (workspace, вкладка Docs).
    pub fn debug_seed_wiki_docs(&mut self) {
        self.debug_workspace_seed();
        self.tab = crate::app::Tab::Docs;
        let doc = Self::debug_wiki_doc();
        self.debug_wiki_seed(WikiCtx::Docs, Self::debug_wiki_slugs(), Some(doc));
    }

    /// Сид формы правки открытого документа.
    pub fn debug_open_wiki_edit(&mut self) {
        self.debug_seed_wiki_docs();
        self.wiki_start_edit(WikiCtx::Docs);
    }

    /// Сид пустой формы нового документа (кандидат мока).
    pub fn debug_open_wiki_new(&mut self) {
        self.debug_workspace_seed();
        self.tab = crate::app::Tab::Docs;
        let empty = crate::wiki::WikiDoc {
            slug: "Projects/uwuwu/Alpha".into(),
            title: "Alpha".into(),
            updated: String::new(),
            body: String::new(),
            blob_sha: "seed-sha".into(),
        };
        self.debug_wiki_seed(WikiCtx::Docs, Self::debug_wiki_slugs(), Some(empty));
        self.wiki_new_doc(WikiCtx::Docs, "Projects/uwuwu", "Projects/uwuwu");
    }

    /// Сид пустого дерева Документации.
    pub fn debug_open_wiki_empty(&mut self) {
        self.debug_workspace_seed();
        self.tab = crate::app::Tab::Docs;
        self.debug_wiki_seed(WikiCtx::Docs, Vec::new(), None);
    }

    /// Сид ошибки загрузки списка Документации.
    pub fn debug_open_wiki_error(&mut self) {
        self.debug_workspace_seed();
        self.tab = crate::app::Tab::Docs;
        let st = self.wiki_state_mut(WikiCtx::Docs);
        st.context_key = "Projects/uwuwu".into();
        st.slugs = crate::load::Load::Failed("сервер недоступен".into());
    }

    /// Сид формы правки статьи опыта.
    pub fn debug_open_experience_edit(&mut self) {
        self.debug_open_experience();
        self.wiki_start_edit(WikiCtx::Experience);
    }

    /// Сид пустой формы нового документа опыта.
    pub fn debug_open_experience_new(&mut self) {
        self.debug_open_experience();
        self.wiki_new_doc(WikiCtx::Experience, "Experience", "Experience");
    }

    /// Сид глобального экрана Опыта с открытым документом.
    pub fn debug_open_experience(&mut self) {
        self.debug_workspace_seed();
        self.screen = crate::app::Screen::Experience;
        let doc = crate::wiki::WikiDoc {
            slug: "Experience/Note".into(),
            title: "Заметка опыта".into(),
            updated: "12.12 09:00".into(),
            body: "Текст статьи опыта.\n\n[файл](https://example.test/file.pdf)\n".into(),
            blob_sha: "seed-sha".into(),
        };
        self.debug_wiki_seed(
            WikiCtx::Experience,
            vec!["Experience/Note".into(), "Experience/Guide/start".into()],
            Some(doc),
        );
    }
}

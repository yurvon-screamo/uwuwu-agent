//! Гостевой экран публичной документации (#2446): верхний бар с
//! поиском и «Войти», список разделов слева, чтение справа. Ошибки
//! запросов обрабатываются локально экрана — центральный 401-контур
//! гостя на вход не утаскивает; фоновые опросы сюда не ходят.

use super::app::{App, Screen};
use crate::api::PublicListData;
use crate::public::PublicLoad;
use crate::theme;
use egui::RichText;

impl App {
    /// Вход на экран публичной документации (#2446): список читается
    /// один раз, повторный вход состояние не сбрасывает.
    pub(crate) fn open_public_docs(&mut self) {
        self.screen = Screen::PublicDocs;
        self.ensure_public_loaded(false);
    }

    /// Загрузка публичного списка, если ещё не загружен; ошибка
    /// липкая — повтор только явный (`force` по «Повторить»).
    pub(crate) fn ensure_public_loaded(&mut self, force: bool) {
        let st = &mut self.public;
        if st.list_in_flight && !force {
            return;
        }
        if !force && st.load == PublicLoad::Loaded {
            return;
        }
        if !force && matches!(st.load, PublicLoad::Failed(_)) {
            return;
        }
        st.load = PublicLoad::Loading;
        st.list_in_flight = true;
        self.api.spawn_public_list(self.tx());
    }

    /// Пришёл публичный список (#2446): первая статья открывается
    /// автоматически, если пользователь ещё ничего не выбрал.
    pub(crate) fn on_public_list(&mut self, result: Result<PublicListData, String>) {
        self.public.list_in_flight = false;
        match result {
            Ok(data) => {
                self.public.guide_title = data.guide_title;
                self.public.entries = data.docs;
                self.public.load = PublicLoad::Loaded;
                if self.public.active.is_none() {
                    if let Some(first) = self.public.entries.first() {
                        let slug = first.slug.clone();
                        self.open_public_doc(slug);
                    }
                }
            }
            Err(e) => {
                self.public.load = PublicLoad::Failed(crate::api::wiki_error_text(&e));
            }
        }
    }

    /// Открыть статью публичного списка.
    pub(crate) fn open_public_doc(&mut self, slug: String) {
        let st = &mut self.public;
        st.active = Some(slug.clone());
        st.doc = None;
        st.doc_loading = true;
        st.doc_error = None;
        self.api.spawn_public_doc(self.tx(), slug);
    }

    /// Пришёл публичный документ (#2446): ответ не того слага,
    /// что активен, не применяется (поздний ответ после клика).
    pub(crate) fn on_public_doc(
        &mut self,
        slug: String,
        result: Result<crate::public::PublicDoc, String>,
    ) {
        if self.public.active.as_deref() != Some(slug.as_str()) {
            return;
        }
        self.public.doc_loading = false;
        match result {
            Ok(doc) => {
                self.public.doc = Some(doc);
                self.public.doc_error = None;
            }
            Err(e) => {
                self.public.doc_error = Some(crate::api::wiki_error_text(&e));
            }
        }
    }

    /// Экран гостя целиком: своя шапка вместо проектной, орбы фона.
    pub(crate) fn public_view(&mut self, ui: &mut egui::Ui) {
        self.ensure_public_loaded(false);
        self.public_top_bar(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                self.public_body(ui);
            });
    }

    /// Шапка макета: бренд, подпись «Документация», поиск (широкая
    /// ширина) и «Войти» справа; на узкой поиск уходит под заголовок.
    fn public_top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("public_top")
            .frame(
                egui::Frame::new()
                    .fill(theme::alpha(theme::SURFACE_LOW, 217))
                    .inner_margin(egui::Margin::symmetric(16, 7)),
            )
            .show(ui, |ui| {
                let bottom = ui.max_rect().bottom() - 0.5;
                ui.painter().line_segment(
                    [
                        egui::pos2(ui.max_rect().left(), bottom),
                        egui::pos2(ui.max_rect().right(), bottom),
                    ],
                    egui::Stroke::new(1.0, theme::BORDER),
                );
                let wide = ui.available_width() >= 620.0;
                ui.horizontal(|ui| {
                    // Тёмная плашка логотипа с рамкой эталона (#2551 S7).
                    egui::Frame::new()
                        .fill(theme::alpha(theme::FIELD_BG, 235))
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("◈").monospace().size(13.0).color(theme::MINT),
                                );
                                ui.label(
                                    RichText::new("UWUWU")
                                        .monospace()
                                        .size(13.0)
                                        .strong()
                                        .color(theme::MINT),
                                );
                            });
                        });
                    if wide {
                        ui.add_space(8.0);
                        // Голубая подпись «Документация» эталона.
                        ui.label(RichText::new("Документация").color(theme::SKY));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::icons::login_primary_button(ui, "Войти", "Войти") {
                            self.screen = Screen::Login;
                        }
                        if wide {
                            ui.add_space(8.0);
                            self.public_search(ui, 224.0);
                        }
                    });
                });
            });
    }

    /// Поле клиентского фильтра по загруженному списку (#2446):
    /// лупа внутри рамки поля эталона (#2551 S7).
    pub(crate) fn public_search(&mut self, ui: &mut egui::Ui, width: f32) {
        let w = width.min(ui.available_width());
        egui::Frame::new()
            .fill(theme::alpha(theme::FIELD_BG, 235))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(3))
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                // Текст по центру рамки (#2551-ревью Low): высота
                // инпута не выше строки лупы, ряд центрирует обоих.
                ui.style_mut().spacing.interact_size.y = 20.0;
                ui.horizontal(|ui| {
                    crate::icons::search_icon(ui, 15.0, theme::TEXT_DIM);
                    ui.add_space(2.0);
                    let edit = egui::TextEdit::singleline(&mut self.public.query)
                        .frame(egui::Frame::NONE)
                        .hint_text(
                            egui::RichText::new("Поиск по разделам...").color(theme::TEXT_DIM),
                        )
                        .desired_width((w - 42.0).max(60.0));
                    let resp = ui.add(edit);
                    resp.accessible_name("Поиск по документации");
                });
            });
    }
}

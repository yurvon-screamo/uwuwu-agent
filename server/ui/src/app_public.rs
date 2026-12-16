//! Гостевой экран публичной документации (#2446): верхний бар с
//! поиском и «Войти», список разделов слева, чтение справа. Ошибки
//! запросов обрабатываются локально экрана — центральный 401-контур
//! гостя на вход не утаскивает; фоновые опросы сюда не ходят.

use super::app::{App, Screen};
use crate::api::PublicListData;
use crate::button::{Btn, Icon};
use crate::theme;
use egui::RichText;

impl App {
    // Перехода на экран из продакшн-UI больше нет: ссылка
    // «Документация» на входе удалена по эталону login (#2654 S2);
    // экран остаётся для сидов/прямого входа, загрузку ведёт
    // ensure_public_loaded из его же вью.

    /// Загрузка публичного списка, если ещё не загружен; ошибка
    /// липкая — повтор только явный (`force` по «Повторить»).
    pub(crate) fn ensure_public_loaded(&mut self, force: bool) {
        let st = &mut self.public;
        if st.list_in_flight && !force {
            return;
        }
        if !force && st.entries.is_done() {
            return;
        }
        if !force && st.entries.error().is_some() {
            return;
        }
        st.entries = crate::load::Load::Loading;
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
                self.public.entries = crate::load::Load::Done(data.docs);
                if self.public.active.is_none() {
                    if let Some(first) = self
                        .public
                        .entries
                        .get()
                        .and_then(|entries| entries.first())
                    {
                        let slug = first.slug.clone();
                        self.open_public_doc(slug);
                    }
                }
            }
            Err(e) => {
                self.public.entries = crate::load::Load::Failed(crate::api::wiki_error_text(&e));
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
        crate::page::top_bar(ui, "public_top", false, |ui| {
            let wide = ui.available_width() >= crate::page::BP_MOBILE;
            ui.horizontal(|ui| {
                // Тёмная плашка логотипа с рамкой эталона (#2551 S7).
                egui::Frame::new()
                    .fill(theme::FIELD_BG)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                    .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_3))
                    .show(ui, |ui| {
                        // Высота плашки — по её строке, а не по interact_size
                        // темы (34): иначе рамка с меткой раздувает ряд шапки
                        // до 42pt (тот же приём, что у поля поиска ниже).
                        ui.style_mut().spacing.interact_size.y = 20.0;
                        ui.horizontal(|ui| {
                            // Ромб пейтером, как в глобальной шапке
                            // (#2531 Low 1): текстовый глиф ◈ фолбэком
                            // шрифта рисовался залитым и раздувал строку
                            // шапки до 42pt.
                            crate::icons::diamond_icon(ui, 13.0, theme::MINT);
                            ui.add_space(theme::SPACE_4);
                            ui.label(
                                RichText::new("UWUWU")
                                    .monospace()
                                    .size(theme::TEXT_13)
                                    .strong()
                                    .color(theme::MINT),
                            );
                        });
                    });
                if wide {
                    ui.add_space(theme::SPACE_8);
                    // Голубая подпись «Документация» эталона.
                    ui.label(RichText::new("Документация").color(theme::SKY));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Btn::new("Войти").icon(Icon::Logout).show(ui) {
                        self.screen = Screen::Login;
                    }
                    if wide {
                        ui.add_space(theme::SPACE_8);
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
        // Точная ширина аллокации + LTR (#2654 S6): поле живёт в
        // RTL-шапке — лупа слева от текста, ширина поля задана.
        ui.allocate_ui_with_layout(
            egui::vec2(w, 30.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                egui::Frame::new()
                    .fill(theme::FIELD_BG)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                    .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_5))
                    .show(ui, |ui| {
                        ui.style_mut().spacing.interact_size.y = 20.0;
                        ui.horizontal(|ui| {
                            crate::icons::search_icon(ui, 15.0, theme::TEXT_DIM);
                            ui.add_space(theme::SPACE_2);
                            let edit = egui::TextEdit::singleline(&mut self.public.query)
                                .frame(egui::Frame::NONE)
                                .hint_text(
                                    egui::RichText::new("Поиск по разделам...")
                                        .color(theme::TEXT_DIM),
                                )
                                .desired_width((w - 42.0).max(60.0));
                            let resp = ui.add(edit);
                            resp.accessible_name("Поиск по документации");
                        });
                    });
            },
        );
    }
}

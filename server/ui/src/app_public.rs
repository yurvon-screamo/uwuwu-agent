//! Гостевой экран публичной документации (#2446): верхний бар с
//! поиском и «Войти», список разделов слева, чтение справа. Ошибки
//! запросов обрабатываются локально экрана — центральный 401-контур
//! гостя на вход не утаскивает; фоновые опросы сюда не ходят.

use super::app::{App, Screen};
use crate::api::PublicListData;
use crate::public::{entry_matches, PublicLoad};
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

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
                    ui.label(
                        RichText::new("◈ ")
                            .monospace()
                            .size(15.0)
                            .color(theme::MINT),
                    );
                    ui.label(
                        RichText::new("UWUWU")
                            .monospace()
                            .size(15.0)
                            .strong()
                            .color(theme::MINT),
                    );
                    if wide {
                        ui.add_space(8.0);
                        ui.label(RichText::new("Документация").color(theme::TEXT_DIM));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, "Войти") {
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

    /// Поле клиентского фильтра по загруженному списку (#2446).
    fn public_search(&mut self, ui: &mut egui::Ui, width: f32) {
        let edit = egui::TextEdit::singleline(&mut self.public.query)
            .hint_text(egui::RichText::new("Поиск по разделам...").color(theme::TEXT_DIM))
            .desired_width(width.min(ui.available_width()));
        let resp = ui.add(edit);
        resp.accessible_name("Поиск по документации");
    }

    fn public_body(&mut self, ui: &mut egui::Ui) {
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let w = avail_w.min(1024.0);
        let side = ((avail_w - w) / 2.0).max(0.0);
        ui.horizontal_top(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_max_width(w);
                self.public_heading(ui, avail_w < 620.0);
                ui.add_space(12.0);
                match self.public.load.clone() {
                    PublicLoad::Loading => {
                        ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    }
                    PublicLoad::Failed(e) => {
                        ui.label(RichText::new(e).color(theme::ERROR));
                        ui.add_space(8.0);
                        if widgets::ghost_button(ui, "Повторить") {
                            self.ensure_public_loaded(true);
                        }
                    }
                    PublicLoad::Loaded => {
                        if avail_w < 620.0 {
                            self.public_stacked(ui, w, avail_h);
                        } else {
                            self.public_columns(ui, w, avail_h);
                        }
                    }
                }
            });
        });
    }

    /// Заголовок справочника — H1 гайда из DTO; счётчик — живой.
    fn public_heading(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let title = if self.public.guide_title.is_empty() {
            "Документация".to_string()
        } else {
            self.public.guide_title.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).size(22.0).strong().color(theme::TEXT));
            if self.public.load == PublicLoad::Loaded {
                let n = self.public.entries.len();
                ui.label(
                    RichText::new(widgets::plural(n, "статья", "статьи", "статей"))
                        .color(theme::TEXT_DIM),
                );
            }
        });
        if narrow && self.public.load == PublicLoad::Loaded {
            ui.add_space(8.0);
            self.public_search(ui, ui.available_width());
        }
    }

    fn public_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, add);
    }

    /// Широкая раскладка макета: список 280px слева, чтение справа.
    fn public_columns(&mut self, ui: &mut egui::Ui, w: f32, avail_h: f32) {
        let body_h = (avail_h - 64.0).max(160.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, body_h),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(280.0, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| Self::public_card(ui, |ui| self.public_list_pane(ui)),
                );
                ui.add_space(16.0);
                ui.allocate_ui_with_layout(
                    egui::vec2((w - 296.0).max(160.0), body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| Self::public_card(ui, |ui| self.public_reader(ui)),
                );
            },
        );
    }

    /// Узкая ширина макета: список и чтение стопкой карточками.
    fn public_stacked(&mut self, ui: &mut egui::Ui, w: f32, avail_h: f32) {
        let list_h = ((avail_h - 120.0) * 0.35).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, list_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| Self::public_card(ui, |ui| self.public_list_pane(ui)),
        );
        ui.add_space(12.0);
        let main_h = (avail_h - 120.0 - list_h - 12.0).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(w, main_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| Self::public_card(ui, |ui| self.public_reader(ui)),
        );
    }

    /// Список разделов: группы по `##`, статьи, активная подсвечена.
    fn public_list_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("РАЗДЕЛЫ")
                .monospace()
                .size(12.0)
                .color(theme::TEXT_DIM),
        );
        ui.separator();
        let query = self.public.query.to_lowercase();
        let entries = self.public.entries.clone();
        let active = self.public.active.clone();
        let mut opened: Option<String> = None;
        let mut last_group: Option<String> = None;
        let mut shown = 0usize;
        ScrollArea::vertical()
            .id_salt("public_list_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in entries.iter().filter(|e| entry_matches(e, &query)) {
                    shown += 1;
                    if last_group.as_deref() != Some(entry.group.as_str()) {
                        last_group = Some(entry.group.clone());
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(entry.group.clone())
                                .strong()
                                .color(theme::TEXT),
                        );
                    }
                    let is_active = active.as_deref() == Some(entry.slug.as_str());
                    if ui
                        .selectable_label(is_active, entry.title.clone())
                        .clicked()
                        && !is_active
                    {
                        opened = Some(entry.slug.clone());
                    }
                }
                if shown == 0 {
                    ui.add_space(8.0);
                    let text = if query.is_empty() {
                        "Статей пока нет"
                    } else {
                        "Ничего не найдено"
                    };
                    ui.label(RichText::new(text).color(theme::TEXT_DIM));
                }
            });
        if let Some(slug) = opened {
            self.open_public_doc(slug);
        }
    }

    /// Чтение статьи: крошки группа/слаг, заголовок, markdown-тело
    /// существующим рендером авторизованной вики.
    fn public_reader(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .id_salt("public_reader_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.public.doc_loading && self.public.doc.is_none() {
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    return;
                }
                if let Some(err) = self.public.doc_error.clone() {
                    ui.label(RichText::new(err).color(theme::ERROR));
                    ui.add_space(8.0);
                    if widgets::ghost_button(ui, "Повторить") {
                        if let Some(slug) = self.public.active.clone() {
                            self.open_public_doc(slug);
                        }
                    }
                    return;
                }
                let Some(doc) = self.public.doc.clone() else {
                    ui.label(RichText::new("Выберите статью").color(theme::TEXT_DIM));
                    return;
                };
                let group = self
                    .public
                    .entries
                    .iter()
                    .find(|e| e.slug == doc.slug)
                    .map(|e| e.group.clone())
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!("{group} / {}", doc.slug))
                        .size(12.0)
                        .monospace()
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(&doc.title)
                        .size(24.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add_space(12.0);
                widgets::markdown(ui, &mut self.commonmark, &doc.body);
            });
    }
}

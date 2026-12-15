//! Топбар workspace-экрана (#2433, вынос из app.rs): переключатель
//! проектов, вкладки и кнопка новой задачи.

use super::app::{App, Screen, Tab};
use crate::theme;
use egui::RichText;

/// Текст переключателя проектов макета: ◈ + ИМЯ ПРОЕКТА (mint) + шеврон.
fn project_label(name: &str) -> egui::text::LayoutJob {
    use egui::text::{ByteIndex, LayoutSection};
    let fmt = |color| egui::TextFormat {
        font_id: egui::FontId::monospace(13.0),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let push = |job: &mut egui::text::LayoutJob, text: &str, color| {
        let start = job.text.len();
        job.text.push_str(text);
        job.sections.push(LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
            format: fmt(color),
        });
    };
    push(&mut job, "◈ ", theme::MINT);
    // Имя проекта — как есть, без капса (S2 #2508).
    push(&mut job, name, theme::MINT);
    // Кастомный попап (#2416) рисует шеврон сам — ComboBox больше нет.
    push(&mut job, " ⌄", theme::TEXT_DIM);
    job
}

impl App {
    fn project_combo(&mut self, ui: &mut egui::Ui) {
        let current = self.project.clone();
        // Видимая подпись «Проект» убрана по слову владельца (#2368) —
        // доступное имя отдаём только дереву доступности (#2371).
        // Компактный бокс переключателя макета: тёмная заливка, волосная
        // рамка, поля кнопки меньше дефолтных (scoped-стиль, #2370).
        ui.scope(|ui| {
            let style = ui.style_mut();
            style.visuals.widgets.inactive.bg_fill = theme::FIELD_BG;
            style.visuals.widgets.inactive.weak_bg_fill = theme::FIELD_BG;
            // Открытый попап: у триггера активная мятная рамка (S3,
            // #2551 S2 — прежняя строка BORDER перекрывала её следом).
            style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(
                1.0,
                if self.project_selector_open {
                    theme::MINT
                } else {
                    theme::BORDER
                },
            );
            style.visuals.widgets.hovered.bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.weak_bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, theme::MINT);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            // Кастомный попап вместо ComboBox (#2416): ComboBox не
            // открывается в egui_kittest — снятие project-selector-popup
            // требует детерминированного Area-попапа под кнопкой.
            // Селектор по контенту эталона (#2551 S2), без растяжения
            // на всю ширину строки мобильной шапки.
            let btn = egui::Button::new(project_label(&current));
            let resp = ui.add(btn);
            resp.clone().accessible_name("Проект");
            if resp.clicked() {
                let was = self.project_selector_open;
                self.project_selector_open = !was;
            }
            if self.project_selector_open {
                self.project_selector_popup(ui, &resp);
            }
        });
    }

    /// Попап переключателя проектов (#2416): Area под кнопкой,
    /// ◈ + имя у пунктов, галочка у текущего; клик выбирает и
    /// закрывает, клик вне попапа (и не по кнопке) закрывает.
    fn project_selector_popup(&mut self, ui: &mut egui::Ui, button: &egui::Response) {
        let current = self.project.clone();
        let pos = egui::pos2(button.rect.left(), button.rect.bottom() + 4.0);
        let mut chosen: Option<String> = None;
        let popup = egui::Area::new(egui::Id::unique("project_selector_popup"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::SURFACE_HIGH)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .inner_margin(egui::Margin::same(6))
                    .corner_radius(egui::CornerRadius::same(4))
                    // Тень попапа эталона (#2551 S2).
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 16,
                        spread: 0,
                        color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                    })
                    .show(ui, |ui| {
                        ui.set_width(220.0);
                        ui.vertical(|ui| {
                            chosen = popup_items(ui, &self.project_names(), &current);
                        });
                    })
                    .response
                    .rect
            });
        if let Some(p) = chosen {
            self.project = p;
            self.card = None;
            self.project_selector_open = false;
            // Показанные значения старого проекта не живут (#2507).
            self.revealed.clear();
            self.revealing.clear();
            self.refresh_board();
            self.refresh_goals();
            if self.tab == Tab::Secrets {
                self.load_secrets();
            }
            return;
        }
        // Клик вне попапа и кнопки закрывает (#2416).
        let clicked_outside = ui.ctx().input(|i| {
            i.pointer.any_click()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !popup.inner.contains(pos) && !button.rect.contains(pos))
        });
        if clicked_outside {
            self.project_selector_open = false;
        }
    }

    /// Одна вкладка топбара: кнопка + активация с перечитыванием
    /// экрана (общая точка обычной и равномерной строк, #2531).
    fn tab_btn(&mut self, ui: &mut egui::Ui, tab: Tab, name: &str, size: f32) {
        let active = self.tab == tab;
        let text = RichText::new(name).size(size).color(if active {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        });
        // Truncate: подпись не переносится посреди слова ни на
        // самой узкой ячейке (обрезается эллипсисом в крайнем случае).
        let btn = egui::Button::new(text)
            .truncate()
            .fill(if active {
                theme::SURFACE_HIGH
            } else {
                egui::Color32::TRANSPARENT
            })
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(4));
        if ui.add(btn).clicked() {
            self.tab = tab;
            match tab {
                Tab::Board => self.refresh_board(),
                Tab::Goals => self.refresh_goals(),
                Tab::Schedule => self.refresh_crons(),
                Tab::Docs => {}
                Tab::Secrets => self.load_secrets(),
            }
        }
    }

    fn tabs_row(&mut self, ui: &mut egui::Ui) {
        for (tab, name) in [
            (Tab::Board, "Доска"),
            (Tab::Goals, "Цели"),
            (Tab::Schedule, "Расписание"),
            (Tab::Docs, "Документация"),
            (Tab::Secrets, "Секреты"),
        ] {
            self.tab_btn(ui, tab, name, 14.0);
        }
    }

    /// Кнопка возврата на общий список проектов (#2416): рамка и
    /// стрелка макета «← Проекты» (S2 #2508).
    fn projects_button(&mut self, ui: &mut egui::Ui) {
        // Узкая ширина (#2531 S2): компактная квадратная «←» вместо
        // полной текстовой — эталон мобильного топбара. Порог — по
        // ширине вьюпорта: на планшете аллокация зоны уже 620, а
        // эталон держит текстовую кнопку (#2551 S2).
        if ui.ctx().viewport_rect().width() < 620.0 {
            let btn = egui::Button::new(RichText::new("←").color(theme::TEXT))
                .fill(theme::FIELD_BG)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(4))
                .min_size(egui::vec2(34.0, 34.0));
            if ui.add(btn).accessible_name("Проекты").clicked() {
                self.screen = Screen::Projects;
                self.project_selector_open = false;
                self.card = None;
                self.refresh_projects();
            }
            return;
        }
        let btn = egui::Button::new(RichText::new("← Проекты").color(theme::TEXT))
            .fill(theme::FIELD_BG)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4));
        // Доступное имя — прежнее «Проекты»: шаги кликают по нему.
        if ui.add(btn).accessible_name("Проекты").clicked() {
            self.screen = Screen::Projects;
            self.project_selector_open = false;
            self.card = None;
            self.refresh_projects();
        }
    }

    /// Вкладки равномерной строкой на всю ширину (мобильный топбар).
    /// Ячейки пропорциональны длинам подписей (Low 1 ревью раунда 2):
    /// равные 1/5 на 300px обрезали «Документацию» эллипсисом, а
    /// пропорциональные дают длинным подписям их ширину без переноса.
    fn tabs_row_spread(&mut self, ui: &mut egui::Ui) {
        let total = ui.available_width();
        // Паддинги вкладок (#2551 S2): активная плашка эталона имеет
        // горизонтальный воздух («квадрат вплотную к тексту» аудита —
        // дефект прежнего x=1). На самой узкой ширине паддинг меньше,
        // иначе «Документация» не влезала в ячейку.
        ui.scope(|ui| {
            ui.style_mut().spacing.button_padding.x = if total < 340.0 { 2.0 } else { 6.0 };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (tab, name, weight) in [
                    (Tab::Board, "Доска", 5.0),
                    (Tab::Goals, "Цели", 4.5),
                    (Tab::Schedule, "Расписание", 9.0),
                    (Tab::Docs, "Документация", 12.0),
                    (Tab::Secrets, "Секреты", 7.0),
                ] {
                    let cell = total * weight / 37.5;
                    // Единый кегль ряда по ОБЩЕЙ ширине (Low ревью раунда 3):
                    // смешанный размер по ячейкам давал «Доска»/«Цели»
                    // мельче длинных подписей в одном ряду.
                    let size = if total < 340.0 { 10.0 } else { 12.5 };
                    // Фиксированная высота ячейки (#2551 S2): аллокация
                    // высотой 0 ставила вкладки «лесенкой» — каждая на
                    // свою высоту кнопки относительно центра ряда.
                    ui.allocate_ui_with_layout(
                        egui::vec2(cell, 32.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| self.tab_btn(ui, tab, name, size),
                    );
                }
            });
        });
    }

    fn new_task_button(&mut self, ui: &mut egui::Ui) {
        // «+ Новая задача» живёт только на вкладке «Доска» (S2 #2508);
        // статус-строка ошибок уехала в баннер под топбаром.
        if self.tab == Tab::Board && crate::widgets::primary_button(ui, "+  Новая задача")
        {
            // Свежая модалка — чистый фокус (ревью раунда 3 Low-2): paste
            // без клика в поле уходит в дефолт «Постановка», не в поле
            // прошлой сессии.
            self.attach_focus = None;
            self.new_task.open = true;
        }
        if !self.status_line.is_empty() && !self.status_line.starts_with("Ошибка") {
            ui.label(RichText::new(&self.status_line).color(theme::TEXT_DIM));
        }
    }

    /// Квадратная «[+]» мобильной шапки (S2 #2508): только на «Доске».
    fn new_task_button_compact(&mut self, ui: &mut egui::Ui) {
        if self.tab != Tab::Board {
            return;
        }
        let btn = egui::Button::new(RichText::new("+").strong().color(theme::ON_MINT))
            .fill(theme::MINT)
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(4))
            .min_size(egui::vec2(34.0, 34.0));
        let resp = ui.add(btn).accessible_name("Новая задача");
        if resp.clicked() {
            self.attach_focus = None;
            self.new_task.open = true;
        }
    }

    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    // Непрозрачная заливка (#2598): альфа 217 поверх
                    // того же тёмного фона читалась прозрачной шапкой.
                    .fill(theme::SURFACE_LOW)
                    // Узкий экран (#2443): поля шапки уже, иначе второй
                    // этаж тулбара на 300pt не влезает.
                    .inner_margin(egui::Margin::symmetric(
                        if ui.available_width() < 620.0 { 8 } else { 16 },
                        10,
                    )),
            )
            .show(ui, |ui| {
                // Однородная заливка панели (surface-container-low):
                // орбы сквозь топбар не просвечивают (S1 #2508).
                let bottom = egui::pos2(ui.max_rect().right(), ui.max_rect().bottom() - 0.5);
                ui.painter().line_segment(
                    [
                        egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 0.5),
                        bottom,
                    ],
                    egui::Stroke::new(1.0, theme::BORDER),
                );
                // Узкий экран (#2368): строки вместо одной переполненной.
                // Планшетный диапазон держит одну строку как эталон
                // board_tablet (C4 #2425): переполнение начинается ~620.
                if ui.available_width() < 620.0 {
                    // Два этажа вместо трёх (#2443): вкладки и первичное
                    // действие делят вторую строку; паддинги кнопок на
                    // узкой ширине сжаты, иначе на 300pt вторая строка
                    // переполнялась и «Расписание» уезжало под кнопку
                    // (доказано снимком board-300).
                    ui.scope(|ui| {
                        let st = ui.style_mut();
                        st.spacing.button_padding = egui::vec2(3.0, 6.0);
                        // Шрифт кнопок 13pt на узкой ширине: на 300pt
                        // иначе вкладка «Расписание» не влезала целиком.
                        st.text_styles
                            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
                        // Первая строка (S2 #2508): возврат, переключатель
                        // проекта и квадратная [+] справа.
                        ui.horizontal(|ui| {
                            self.projects_button(ui);
                            self.project_combo(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    self.new_task_button_compact(ui);
                                },
                            );
                        });
                        ui.separator();
                        // Вторая строка — вкладки равномерно по ширине
                        // (#2531 S2, эталон мобильного топбара).
                        self.tabs_row_spread(ui);
                    });
                    return;
                }
                // Планшетный диапазон (700px, #2531 S3): компактные
                // вкладки в одну строку — «+ Новая задача» больше
                // не наезжает на «Документацию».
                let compact = ui.available_width() < 900.0;
                ui.scope(|ui| {
                    if compact {
                        let st = ui.style_mut();
                        st.spacing.button_padding = egui::vec2(6.0, 5.0);
                        st.text_styles
                            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
                    }
                    if compact && self.tab == Tab::Board {
                        // Планшет (#2551 S2/S3): зона «+ Новая задача»
                        // аллоцируется первой явной шириной, вкладки
                        // живут в оставшейся — кнопка больше не
                        // наезжает на «Документацию» (дефект аудита).
                        let btn_w = ui.ctx().fonts_mut(|f| {
                            f.layout_no_wrap(
                                "+  Новая задача".to_string(),
                                egui::FontId::proportional(13.0),
                                egui::Color32::WHITE,
                            )
                            .size()
                            .x
                        }) + 28.0;
                        ui.horizontal(|ui| {
                            let left_w = (ui.available_width() - btn_w).max(200.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(left_w, 0.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    self.projects_button(ui);
                                    self.project_combo(ui);
                                    ui.separator();
                                    ui.horizontal_wrapped(|ui| self.tabs_row(ui));
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(btn_w, 0.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| self.new_task_button(ui),
                            );
                        });
                        return;
                    }
                    ui.horizontal(|ui| {
                        self.projects_button(ui);
                        self.project_combo(ui);
                        ui.separator();
                        ui.horizontal_wrapped(|ui| self.tabs_row(ui));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.new_task_button(ui);
                        });
                    });
                });
            });
    }
}

/// Пункты попапа переключателя (#2416, S4 #2508): текущий проект —
/// тёмная подсветка строки и мятная галочка справа пейтером
/// (глифа ✓ в шрифте UI нет), текст читаем на обоих фонах.
fn popup_items(ui: &mut egui::Ui, names: &[String], current: &str) -> Option<String> {
    let mut chosen = None;
    for p in names {
        let is_current = p == current;
        let fill = if is_current {
            theme::SURFACE_HIGH
        } else {
            egui::Color32::TRANSPARENT
        };
        let mut label_clicked = false;
        let frame = egui::Frame::new()
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(3))
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_width(204.0);
                ui.horizontal(|ui| {
                    let item =
                        egui::RichText::new(format!("◈ {p}"))
                            .monospace()
                            .color(if is_current {
                                theme::MINT
                            } else {
                                theme::TEXT_DIM
                            });
                    label_clicked = ui.selectable_label(false, item).clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if is_current {
                            crate::icons::check_icon(ui, 14.0);
                        }
                    });
                });
            });
        let frame_clicked = frame.response.interact(egui::Sense::click()).clicked();
        if label_clicked || frame_clicked {
            chosen = Some(p.clone());
        }
        ui.add_space(2.0);
    }
    chosen
}

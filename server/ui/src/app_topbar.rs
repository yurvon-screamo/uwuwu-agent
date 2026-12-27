//! Топбар workspace-экрана (#2433, вынос из app.rs): переключатель
//! проектов, вкладки и кнопка новой задачи.

use super::app::{App, Screen, Tab};
use crate::button::Btn;
use crate::page;
use crate::theme;
use egui::RichText;

/// Кегль ромба переключателя/логотипа эталона: label-sm 10pt
/// (TEXT_11 лестницы крупнее; #2654 S1).
const SWITCHER_DIAMOND_SIZE: f32 = 10.0;

/// Текст переключателя проектов макета: ◈ + ИМЯ ПРОЕКТА (mint) + шеврон.
fn project_label(name: &str) -> egui::text::LayoutJob {
    use egui::text::{ByteIndex, LayoutSection};
    let fmt = |color| egui::TextFormat {
        font_id: egui::FontId::monospace(theme::TEXT_13),
        color,
        ..Default::default()
    };
    // Ромб эталона — label-sm (10pt), имя — label-lg 13pt (#2654 S1:
    // прежде ромб тем же кеглем, что имя, — почти вдвое крупнее).
    let fmt_diamond = |color| egui::TextFormat {
        font_id: egui::FontId::monospace(SWITCHER_DIAMOND_SIZE),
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
    {
        let start = job.text.len();
        job.text.push_str("◈ ");
        job.sections.push(LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(start)..ByteIndex(start + "◈ ".len()),
            format: fmt_diamond(theme::MINT),
        });
    }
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
            // Открытый попап: рамка триггера остаётся нейтральной
            // эталона (#2654 S3; прежняя мятная рамка открытого
            // состояния #2551 расходилась с HTML переключателя).
            style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
            style.visuals.widgets.hovered.bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.weak_bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, theme::MINT);
            style.spacing.button_padding = egui::vec2(8.0, 4.0);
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
                    // Контейнер эталона w-56 py-1 (#2654 S3): строки
                    // на всю ширину, вертикальный воздух только py-1.
                    .inner_margin(theme::inset(0.0, theme::SPACE_4))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                    // Тень попапа эталона (#2551 S2).
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 16,
                        spread: 0,
                        color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                    })
                    .show(ui, |ui| {
                        ui.set_width(224.0);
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
            self.delete_armed = None;
            self.reason_hint_for = None;
            self.project_selector_open = false;
            // Показанные значения старого проекта не живут (#2507).
            self.revealed.clear();
            self.revealing.clear();
            self.refresh_board();
            self.refresh_goals();
            if self.tab == Tab::Schedule {
                self.refresh_crons();
            }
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
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER));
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

    fn tabs_row(&mut self, ui: &mut egui::Ui, size: f32) {
        for (tab, name) in [
            (Tab::Board, "Доска"),
            (Tab::Goals, "Цели"),
            (Tab::Schedule, "Расписание"),
            (Tab::Docs, "Документация"),
            (Tab::Secrets, "Секреты"),
        ] {
            self.tab_btn(ui, tab, name, size);
        }
    }

    /// Кнопка возврата на общий список проектов (#2416): рамка и
    /// стрелка макета «← Проекты» (S2 #2508).
    fn projects_button(&mut self, ui: &mut egui::Ui) {
        // Узкая ширина (#2531 S2): компактная квадратная «←» вместо
        // полной текстовой — эталон мобильного топбара. Порог — по
        // ширине вьюпорта: на планшете аллокация зоны уже 620, а
        // эталон держит текстовую кнопку (#2551 S2).
        if ui.ctx().viewport_rect().width() < crate::page::BP_MOBILE {
            let btn = egui::Button::new(RichText::new("←").color(theme::TEXT))
                .fill(theme::FIELD_BG)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                .min_size(egui::vec2(34.0, 34.0));
            if ui.add(btn).accessible_name("Проекты").clicked() {
                self.screen = Screen::Projects;
                self.project_selector_open = false;
                self.card = None;
                self.delete_armed = None;
                self.reason_hint_for = None;
                self.refresh_projects();
            }
            return;
        }
        let btn = egui::Button::new(RichText::new("← Проекты").color(theme::TEXT))
            .fill(theme::FIELD_BG)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER));
        // Доступное имя — прежнее «Проекты»: шаги кликают по нему.
        if ui.add(btn).accessible_name("Проекты").clicked() {
            self.screen = Screen::Projects;
            self.project_selector_open = false;
            self.card = None;
            self.delete_armed = None;
            self.reason_hint_for = None;
            self.refresh_projects();
        }
    }

    /// Вкладки мобильного топбара естественной ширины (#2654 S3):
    /// плашки px-2.5 py-1 text-body-sm эталона в ряд; на 300px ряд
    /// обрезан правым краем («Секреты» за кадром), как в board_300.
    /// Прежние пропорциональные ячейки сжимали все пять вкладок в
    /// ширину — активная плашка выходила узкой и высокой.
    fn tabs_row_spread(&mut self, ui: &mut egui::Ui) {
        ui.scope(|ui| {
            let st = ui.style_mut();
            st.spacing.button_padding = egui::vec2(10.0, 4.0);
            // Высота плашки эталона py-1 + text-body-sm ≈ 28pt,
            // не interact_size темы 34.
            st.spacing.interact_size.y = 28.0;
            // Высота строки — ROW_H эталона (88pt суммарно с первой
            // строкой): плашка 28 центрируется в 34 аллокацией
            // (#2654 S9, иначе заголовки workspace уезжали на 3px
            // против глобальных экранов — пин page_guides).
            let (row_rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), theme::CONTROL_H),
                egui::Sense::hover(),
            );
            let builder = egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::top_down(egui::Align::Min));
            ui.scope_builder(builder, |ui| {
                ui.add_space((theme::CONTROL_H - 28.0) / 2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                    for (tab, name) in [
                        (Tab::Board, "Доска"),
                        (Tab::Goals, "Цели"),
                        (Tab::Schedule, "Расписание"),
                        (Tab::Docs, "Документация"),
                        (Tab::Secrets, "Секреты"),
                    ] {
                        self.tab_btn(ui, tab, name, theme::TEXT_12);
                    }
                });
            });
        });
    }

    fn new_task_button(&mut self, ui: &mut egui::Ui) {
        // «+ Новая задача» живёт только на вкладке «Доска» (S2 #2508);
        // статус-строка ошибок уехала в баннер под топбаром.
        if self.tab == Tab::Board && Btn::new("+  Новая задача").show(ui) {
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
    /// На вкладке секретов там же компактная «+ Новый» эталона
    /// secrets_mobile (#2654 S8; из шапки страницы скрыта).
    fn new_task_button_compact(&mut self, ui: &mut egui::Ui) {
        if self.tab == Tab::Secrets {
            if Btn::new("+  Новый")
                .height(28.0)
                .name("Новый секрет")
                .show(ui)
            {
                self.open_new_secret();
            }
            return;
        }
        if self.tab != Tab::Board {
            return;
        }
        let btn = egui::Button::new(RichText::new("+").strong().color(theme::ON_MINT))
            .fill(theme::MINT)
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
            .min_size(egui::vec2(34.0, 34.0));
        let resp = ui.add(btn).accessible_name("Новая задача");
        if resp.clicked() {
            self.attach_focus = None;
            self.new_task.open = true;
        }
    }

    /// Шапка workspace: общий каркас [`page::top_bar`] (высота h-12,
    /// поля, линия низа) и ряды контролов — две строки на телефоне,
    /// одна на планшете и десктопе.
    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let stacked = page::is_mobile(ui.available_width());
        page::top_bar(ui, "top", stacked, |ui| self.top_bar_rows(ui));
    }

    fn top_bar_rows(&mut self, ui: &mut egui::Ui) {
        // Узкий экран (#2368): строки вместо одной переполненной.
        // Планшетный диапазон держит одну строку как эталон
        // board_tablet (C4 #2425): переполнение начинается ~620.
        if page::is_mobile(ui.available_width()) {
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
                st.text_styles.insert(
                    egui::TextStyle::Button,
                    egui::FontId::proportional(theme::TEXT_13),
                );
                // Первая строка (S2 #2508) — ряд h-12 общей шапки:
                // возврат, переключатель проекта и квадратная [+] справа.
                page::top_bar_row(ui, page::TOP_BAR_ROW_PAD, |ui| {
                    ui.horizontal(|ui| {
                        self.projects_button(ui);
                        self.project_combo(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.new_task_button_compact(ui);
                        });
                    });
                });
                // Вторая строка (40 по эталону mobile) — вкладки
                // равномерно по ширине (#2531 S2); разделителя между
                // строками в эталоне нет.
                page::top_bar_row(ui, page::TOP_BAR_NAV_PAD, |ui| self.tabs_row_spread(ui));
            });
            return;
        }
        // Планшетный диапазон (700px, #2531 S3): компактные
        // вкладки в одну строку — «+ Новая задача» больше
        // не наезжает на «Документацию».
        let compact = ui.available_width() < crate::page::BP_DESKTOP;
        ui.scope(|ui| {
            if compact {
                let st = ui.style_mut();
                // Поля/кегль эталона планшета (#2654 S3): вкладки
                // px-2.5 py-1 text-body-sm — прежние 13pt с паддингом
                // (6,5) не влезали в одну строку на 700px.
                st.spacing.button_padding = egui::vec2(8.0, 4.0);
                st.text_styles.insert(
                    egui::TextStyle::Button,
                    egui::FontId::proportional(theme::TEXT_12),
                );
            }
            if compact && self.tab == Tab::Board {
                // Планшет (#2551 S2/S3): зона «+ Новая задача»
                // аллоцируется первой явной шириной, вкладки
                // живут в оставшейся — кнопка больше не
                // наезжает на «Документацию» (дефект аудита).
                let btn_w = ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        "+  Новая задача".to_string(),
                        egui::FontId::proportional(theme::TEXT_12),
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
                            ui.horizontal(|ui| self.tabs_row(ui, theme::TEXT_12));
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
                ui.horizontal_wrapped(|ui| self.tabs_row(ui, theme::TEXT_14));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.new_task_button(ui);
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
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
            // Строка эталона px-3 py-2, текст label-md mono (#2654 S3).
            .inner_margin(theme::inset(theme::SPACE_12, theme::SPACE_8))
            .show(ui, |ui| {
                ui.set_width(200.0);
                ui.horizontal(|ui| {
                    let item = egui::RichText::new(format!("◈ {p}"))
                        .monospace()
                        .size(theme::TEXT_11)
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
    }
    chosen
}

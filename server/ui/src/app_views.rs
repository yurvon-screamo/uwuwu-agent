//! Цели и расписание (#1531 С7; визуал — макет Stitch, #2370).
//! Модалки живут в `modals` (выделено по объёму в ревью #2370).

use super::app::{App, CronModal, GoalModal};
use crate::api::{CronRow, GoalRow};
use crate::page::{page_header, page_scroll, PageHead};
use crate::theme;
use crate::widgets;
use egui::RichText;

/// Кегль моно-расписания в карточке крона — дробный, по строке эталона
/// (#2531 S3); вне шкалы кеглей.
/// Кегль мета-строки расписания эталона: text-label-sm 10pt
/// (вне лестницы TEXT_11+, #2654 S5).
const CRON_META_SIZE: f32 = 10.0;

enum RowAction {
    None,
    Edit,
    Delete,
}

/// Действия строки списка справа: иконочные кнопки макета
/// (карандаш/корзина пейтером, F1 #2421); доступные имена уникальны
/// по строке (#2371) — тесты кликают по именам, не по глифам.
fn row_icons(ui: &mut egui::Ui, edit_name: &str, del_name: &str) -> RowAction {
    // Единый хелпер порядка (#2531 S2): ✎ слева, |, 🗑 справа;
    // RTL-обёртка только прижимает ряд к правому краю.
    let mut action = RowAction::None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let (edit, delete) = widgets::icon_actions(ui, edit_name, del_name, true);
        if edit {
            action = RowAction::Edit;
        } else if delete {
            action = RowAction::Delete;
        }
    });
    action
}

impl App {
    pub(crate) fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "goals-page-scroll", |ui| {
                    let count_text = widgets::plural(self.goals.len(), "цель", "цели", "целей");
                    if page_header(
                        ui,
                        PageHead {
                            title: "Цели",
                            glitch: true,
                            count_text: Some(count_text),
                            count_chip_zero: false,
                            action: Some(("+  Новая цель", "＋ Цель")),
                            eyebrow: Some(("◈", "OBJECTIVES // ВЕКТОРЫ РАЗВИТИЯ")),
                            separator: true,
                            inline_action_mobile: true,
                            action_mobile_hidden: false,
                        },
                    ) {
                        self.goal_modal = GoalModal {
                            attach: Default::default(),
                            open: true,
                            id: None,
                            title: String::new(),
                            body: String::new(),
                            status: "open".into(),
                        };
                    }
                    self.goals_list(ui);
                });
            });
    }

    /// Список целей внутри страничного скролла (#2397) — вынесено из
    /// view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn goals_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.goals.is_empty() {
                crate::empty::empty_state(
                    ui,
                    crate::empty::Empty::new("Целей пока нет")
                        .glyph("◎")
                        .subtitle("Создайте первую цель кнопкой выше."),
                );
            }
            let mut edit: Option<GoalRow> = None;
            let mut del: Option<i64> = None;
            for g in self.goals.clone() {
                match self.goal_row(ui, &g) {
                    RowAction::Edit => edit = Some(g.clone()),
                    RowAction::Delete => del = Some(g.id),
                    RowAction::None => {}
                }
            }
            if let Some(g) = edit {
                self.goal_modal = GoalModal {
                    attach: Default::default(),
                    open: true,
                    id: Some(g.id),
                    title: g.title,
                    body: g.body,
                    status: g.status,
                };
            }
            if let Some(id) = del {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/projects/{}/goals/{id}", self.project),
                    serde_json::json!({}),
                );
            }
        }
    }

    fn goal_row(&mut self, ui: &mut egui::Ui, g: &GoalRow) -> RowAction {
        // Подписи карточки — эталон goals (#2531 S6, сверено с HTML
        // в S0): open=«В работе» (и доменный комментарий usecase),
        // closed=«Достигнута». Статусов «Запланирована»/«На паузе»
        // эталона в бинарном домене нет — поименованное отклонение
        // матрицы S0 (прежняя подпись «Активна» — слово B3 #2425 —
        // эталоном карточки не подтверждена).
        // Иконка ✦/◈ перед статусом — как в эталоне, не точка.
        let (label, closed, glyph_color) = if g.status == "closed" {
            ("Достигнута", true, theme::SUCCESS)
        } else {
            ("В работе", false, theme::MINT)
        };
        let mut action = RowAction::None;
        let frame = crate::page::card_frame(theme::SURFACE_LOW).show(ui, |ui| {
            ui.horizontal(|ui| {
                // Глиф/статус эталона (#2654 S5): label-md 11pt,
                // статус text-[11px] font-medium; заголовок —
                // headline-md 18 medium, описание — body-md 14.
                if closed {
                    crate::icons::diamond_icon(ui, 11.0, glyph_color);
                } else {
                    crate::icons::spark_icon(ui, 11.0, glyph_color);
                }
                ui.label(theme::medium(label, theme::TEXT_11, glyph_color));
                action = row_icons(
                    ui,
                    &format!("Редактировать цель: {}", g.title),
                    &format!("Удалить цель: {}", g.title),
                );
            });
            ui.add_space(theme::SPACE_6);
            widgets::wrap_label(
                ui,
                theme::medium(&widgets::soft_breaks(&g.title), theme::TEXT_18, theme::TEXT),
            );
            if !g.body.is_empty() {
                ui.add_space(theme::SPACE_4);
                widgets::wrap_label(
                    ui,
                    RichText::new(widgets::soft_breaks(&g.body))
                        .size(theme::TEXT_14)
                        .color(theme::TEXT_DIM),
                );
            }
        });
        widgets::cyber_hover(
            ui,
            frame.response.rect,
            frame.response.id,
            frame.response.hovered(),
        );
        action
    }

    fn cron_row(&mut self, ui: &mut egui::Ui, c: &CronRow) -> RowAction {
        // Карточка эталона schedule (#2531 S6, сверено с HTML):
        // заголовок с ◈ и иконками одной группой (мобильный баг
        // «ромб в одиночестве» снят), затем чип сырого cron +
        // человеческая подпись + «активо» справа, ниже прошлый/
        // следующий. Строки «Агент:» в эталоне нет.
        let mut action = RowAction::None;
        let frame = crate::page::card_frame(theme::SURFACE_LOW).show(ui, |ui| {
            // Иконки у правого края карточки (#2551 S5): Grid с явной
            // шириной ячейки заголовка (прежняя аллокация высотой 0
            // схлопывалась по заголовку, иконки стояли следом за ним).
            let title_w = (ui.available_width() - 72.0).max(90.0);
            egui::Grid::new(("cron_header", c.title.clone()))
                .num_columns(2)
                .spacing([8.0, 0.0])
                .show(ui, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(title_w, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.horizontal_top(|ui| {
                                // Контурный ромб пейтером (#2654 S5):
                                // текстовый глиф фолбэком рисовался
                                // сплошным зелёным ◆; заголовок эталона —
                                // body-md 14 font-medium.
                                crate::icons::diamond_icon(ui, 11.0, theme::MINT);
                                widgets::wrap_label(
                                    ui,
                                    theme::medium(
                                        &widgets::soft_breaks(&c.title),
                                        theme::TEXT_14,
                                        theme::TEXT,
                                    ),
                                );
                            });
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (edit_clicked, delete_clicked) = widgets::icon_actions(
                            ui,
                            &format!("Редактировать расписание: {}", c.title),
                            &format!("Удалить расписание: {}", c.title),
                            false,
                        );
                        if edit_clicked {
                            action = RowAction::Edit;
                        } else if delete_clicked {
                            action = RowAction::Delete;
                        }
                    });
                    ui.end_row();
                });
            ui.add_space(theme::SPACE_8);
            // Мета-строка эталона (#2654 S5): отступ pl-5 под
            // заголовком, кегль label-sm (10px mono); бейдж —
            // px-1.5 py-0.5 компактный; «Прошлый» приглушён,
            // яркий только «Следующий». Сегменты — по одному
            // виджету: вложенный horizontal() съедает всю ширину
            // ряда и wrap сегменты не переносил (мета уезжала за
            // край на 390, #2654 S9).
            ui.horizontal(|ui| {
                ui.add_space(theme::SPACE_16);
                let meta_w = (ui.available_width() - theme::SPACE_16).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(meta_w, ui.available_height()),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        // Высота ряда меты — по кеглю, не interact 34
                        // темы: иначе бейдж и подписи меты получают
                        // высоту строки 28+ (#2654 S9, пин бейджа S0).
                        ui.style_mut().spacing.interact_size.y = theme::TEXT_16;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = theme::SPACE_12;
                            egui::Frame::new()
                                .fill(theme::SURFACE_HIGHEST)
                                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                                .inner_margin(theme::inset(theme::SPACE_6, theme::SPACE_2))
                                .show(ui, |ui| {
                                    // Высота строки — по кеглю меты:
                                    // interact_size темы (34) раздувал
                                    // бейдж до 28pt (#2654 S9, пин S0).
                                    ui.style_mut().spacing.interact_size.y = 16.0;
                                    ui.label(
                                        RichText::new(&c.schedule)
                                            .monospace()
                                            .size(CRON_META_SIZE)
                                            .color(theme::MINT),
                                    );
                                });
                            if !c.schedule_ru.is_empty() {
                                ui.label(
                                    RichText::new(format!("({})", c.schedule_ru))
                                        .monospace()
                                        .size(CRON_META_SIZE)
                                        .color(theme::TEXT_DIM),
                                );
                            }
                            if c.active {
                                ui.label(theme::medium("активно", theme::TEXT_11, theme::MINT));
                            } else {
                                ui.label(
                                    RichText::new("неактивно")
                                        .size(theme::TEXT_11)
                                        .color(theme::TEXT_DIM),
                                );
                            }
                            ui.label(
                                RichText::new(format!(
                                    "Прошлый: {}",
                                    widgets::fmt_dt_short(c.last_fire_ms)
                                ))
                                .monospace()
                                .size(CRON_META_SIZE)
                                .color(theme::TEXT_DIM),
                            );
                            // «Следующий: значение» — один Job-виджет:
                            // лейбл приглушён, значение яркое, перенос
                            // сегмент не рвёт.
                            let next_text = widgets::fmt_dt_short(c.next_fire_ms);
                            let next_job = {
                                use egui::text::{ByteIndex, LayoutSection};
                                let mut job = egui::text::LayoutJob::default();
                                let fmt = |color| egui::TextFormat {
                                    font_id: egui::FontId::monospace(CRON_META_SIZE),
                                    color,
                                    ..Default::default()
                                };
                                for (text, color) in [
                                    ("Следующий: ", theme::TEXT_DIM),
                                    (next_text.as_str(), theme::TEXT),
                                ] {
                                    let start = job.text.len();
                                    job.text.push_str(text);
                                    job.sections.push(LayoutSection {
                                        leading_space: 0.0,
                                        byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
                                        format: fmt(color),
                                    });
                                }
                                job
                            };
                            ui.label(next_job);
                        });
                    },
                );
            });
        });
        widgets::cyber_hover(
            ui,
            frame.response.rect,
            frame.response.id,
            frame.response.hovered(),
        );
        action
    }

    pub(crate) fn schedule_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "crons-page-scroll", |ui| {
                    let count_text = widgets::plural(self.crons.len(), "задача", "задачи", "задач");
                    if page_header(
                        ui,
                        PageHead {
                            title: "Расписание",
                            glitch: true,
                            count_text: Some(count_text),
                            count_chip_zero: false,
                            action: Some(("+ Новое расписание", "＋ Расписание")),
                            eyebrow: Some(("⌘", "CRON // ПЛАНИРОВЩИК ЗАДАЧ")),
                            separator: true,
                            inline_action_mobile: false,
                            action_mobile_hidden: false,
                        },
                    ) {
                        self.cron_modal = CronModal {
                            attach: Default::default(),
                            open: true,
                            name: String::new(),
                            editing: false,
                            title: String::new(),
                            schedule: String::new(),
                            project: self.project.clone(),
                            agent: "developer".into(),
                            body: String::new(),
                        };
                    }
                    self.crons_list(ui);
                });
            });
    }

    /// Список расписания внутри страничного скролла (#2397) — вынесено
    /// из view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn crons_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.crons.is_empty() {
                crate::empty::empty_state(
                    ui,
                    crate::empty::Empty::new("Расписаний пока нет")
                        .glyph("◷")
                        .subtitle("Добавьте расписание кнопкой выше."),
                );
            }
            let mut edit: Option<CronRow> = None;
            let mut del: Option<String> = None;
            for c in self.crons.clone() {
                match self.cron_row(ui, &c) {
                    RowAction::Edit => edit = Some(c.clone()),
                    RowAction::Delete => del = Some(c.name.clone()),
                    RowAction::None => {}
                }
            }
            if let Some(c) = edit {
                self.cron_modal = CronModal {
                    attach: Default::default(),
                    open: true,
                    name: c.name,
                    editing: true,
                    title: c.title,
                    schedule: c.schedule,
                    project: c.project,
                    agent: c.agent.clone().unwrap_or_else(|| "developer".into()),
                    body: c.body,
                };
            }
            if let Some(name) = del {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/crons/{name}"),
                    serde_json::json!({}),
                );
            }
        }
    }
}

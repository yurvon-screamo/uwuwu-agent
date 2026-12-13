//! Цели и расписание (#1531 С7; визуал — макет Stitch, #2370).
//! Модалки живут в `modals` (выделено по объёму в ревью #2370).

use super::app::{App, CronModal, GoalModal};
use crate::api::{CronRow, GoalRow};
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

enum RowAction {
    None,
    Edit,
    Delete,
}

/// Центрированная колонка страниц «Цели»/«Расписание» (max-w-5xl макета).
pub(crate) fn page_column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width().min(1024.0);
    let side = ((ui.available_width() - w) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.add_space(side);
        ui.allocate_ui_with_layout(
            egui::vec2(w, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            add,
        );
    });
}

/// Шапка страницы списка: eyebrow, заголовок со счётчиком, первичная кнопка.
struct PageHead<'a> {
    glyph: &'a str,
    eyebrow: &'a str,
    title: &'a str,
    count_text: String,
    button_text: &'a str,
    button_name: &'a str,
}

fn page_header(ui: &mut egui::Ui, h: PageHead) -> bool {
    widgets::eyebrow(ui, h.glyph, h.eyebrow);
    ui.add_space(6.0);
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(h.title).size(26.0).strong());
        widgets::count_chip(ui, &h.count_text, theme::SKY);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            clicked = widgets::primary_button_named(ui, h.button_text, h.button_name);
        });
    });
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);
    clicked
}

/// Действия строки списка справа. Пиктограммы макета (карандаш/корзина)
/// в шрифтах egui не гарантированы — приглушённые текстовые кнопки;
/// доступные имена уникальны по строке (#2371).
fn row_icons(ui: &mut egui::Ui, edit_name: &str, del_name: &str) -> RowAction {
    let mut action = RowAction::None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if widgets::text_button_named(
            ui,
            RichText::new("Удалить").small().color(theme::TEXT_DIM),
            del_name,
        ) {
            action = RowAction::Delete;
        }
        if widgets::text_button_named(
            ui,
            RichText::new("Изменить").small().color(theme::TEXT_DIM),
            edit_name,
        ) {
            action = RowAction::Edit;
        }
    });
    action
}

fn panel_frame(fill: egui::Color32, stroke: egui::Stroke) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::same(16))
}
impl App {
    pub(crate) fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_column(ui, |ui| {
                    // Единый страничный скролл (#2397): шапка и список едут
                    // вместе; прежде скролился только список под шапкой.
                    ScrollArea::vertical()
                        .id_salt("goals-page-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let count_text =
                                widgets::plural(self.goals.len(), "цель", "цели", "целей");
                            if page_header(
                                ui,
                                PageHead {
                                    glyph: "◈",
                                    eyebrow: "OBJECTIVES  //  ВЕКТОРЫ РАЗВИТИЯ",
                                    title: "Цели",
                                    count_text,
                                    button_text: "+  Новая цель",
                                    button_name: "＋ Цель",
                                },
                            ) {
                                self.goal_modal = GoalModal {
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
            });
    }

    /// Список целей внутри страничного скролла (#2397) — вынесено из
    /// view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn goals_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.goals.is_empty() {
                ui.add_space(48.0);
                ui.label(RichText::new("пусто").color(theme::TEXT_DIM));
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
        let (label, pill) = if g.status == "closed" {
            ("Достигнута", theme::pill(theme::SUCCESS))
        } else {
            ("В работе", theme::pill(theme::MINT))
        };
        let mut action = RowAction::None;
        panel_frame(
            theme::alpha(theme::SURFACE_LOW, 175),
            egui::Stroke::new(1.0, theme::BORDER),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("◈").monospace().color(theme::MINT));
                widgets::pill(ui, label, &pill);
                action = row_icons(
                    ui,
                    &format!("Редактировать цель: {}", g.title),
                    &format!("Удалить цель: {}", g.title),
                );
            });
            ui.add_space(8.0);
            widgets::wrap_label(
                ui,
                RichText::new(widgets::soft_breaks(&g.title))
                    .size(17.0)
                    .strong(),
            );
            if !g.body.is_empty() {
                ui.add_space(4.0);
                widgets::wrap_label(
                    ui,
                    RichText::new(widgets::soft_breaks(&g.body)).color(theme::TEXT_DIM),
                );
            }
        });
        ui.add_space(12.0);
        action
    }

    fn cron_row(&mut self, ui: &mut egui::Ui, c: &CronRow) -> RowAction {
        let mut action = RowAction::None;
        panel_frame(
            theme::alpha(theme::SURFACE_LOW, 175),
            egui::Stroke::new(1.0, theme::BORDER),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("◈").monospace().color(theme::MINT));
                widgets::wrap_label(ui, RichText::new(widgets::soft_breaks(&c.title)).strong());
                action = row_icons(
                    ui,
                    &format!("Редактировать расписание: {}", c.title),
                    &format!("Удалить расписание: {}", c.title),
                );
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(theme::alpha(theme::SURFACE_HIGHEST, 140))
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::ZERO)
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&c.schedule)
                                .monospace()
                                .size(12.0)
                                .color(theme::MINT),
                        );
                    });
                ui.add_space(6.0);
                ui.label(RichText::new("Прошлый:").color(theme::TEXT_DIM));
                ui.label(
                    RichText::new(widgets::fmt_dt_short(c.last_fire_ms))
                        .monospace()
                        .color(theme::TEXT),
                );
                ui.add_space(10.0);
                ui.label(RichText::new("Следующий:").color(theme::TEXT_DIM));
                ui.label(
                    RichText::new(widgets::fmt_dt_short(c.next_fire_ms))
                        .monospace()
                        .color(theme::TEXT),
                );
            });
        });
        ui.add_space(10.0);
        action
    }

    pub(crate) fn schedule_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_column(ui, |ui| {
                    // Единый страничный скролл (#2397): шапка и список едут
                    // вместе; прежде скролился только список под шапкой.
                    ScrollArea::vertical()
                        .id_salt("crons-page-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let count_text =
                                widgets::plural(self.crons.len(), "задача", "задачи", "задач");
                            if page_header(
                                ui,
                                PageHead {
                                    glyph: "⌘",
                                    eyebrow: "CRON  //  ПЛАНИРОВЩИК ЗАДАЧ",
                                    title: "Расписание",
                                    count_text,
                                    button_text: "+  Добавить",
                                    button_name: "＋ Расписание",
                                },
                            ) {
                                self.cron_modal = CronModal {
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
            });
    }

    /// Список расписания внутри страничного скролла (#2397) — вынесено
    /// из view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn crons_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.crons.is_empty() {
                ui.add_space(48.0);
                ui.label(RichText::new("пусто").color(theme::TEXT_DIM));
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

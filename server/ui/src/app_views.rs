//! Цели, расписание и модалки (#1531 С7; визуал — макет Stitch, #2370).

use super::app::{
    enum_combo_w, App, CronModal, GoalModal, SaveKind, COMPLEXITY_OPTIONS, DEPTH_OPTIONS,
    KIND_OPTIONS, PRIORITY_OPTIONS,
};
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
fn page_column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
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

/// Поле модалки одним блоком: подпись сверху, ввод — от вызывающего;
/// id подписи пробрасывается в контрол (`labelled_by`, #2371).
fn field(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui, egui::Id)) {
    let lab = widgets::field_label(ui, label);
    ui.add_space(4.0);
    let lab_id = lab.id;
    value(ui, lab_id);
    ui.add_space(12.0);
}

impl App {
    pub(crate) fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_column(ui, |ui| {
                    let count_text = widgets::plural(self.goals.len(), "цель", "цели", "целей");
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
                    ScrollArea::vertical()
                        .id_salt("goals-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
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
                        });
                });
            });
    }

    fn goal_row(&mut self, ui: &mut egui::Ui, g: &GoalRow) -> RowAction {
        let (label, pill) = if g.status == "closed" {
            ("Достигнута", theme::pill(theme::SUCCESS))
        } else {
            ("В работе", theme::pill(theme::MINT))
        };
        let mut action = RowAction::None;
        panel_frame(
            theme::alpha(theme::SURFACE_LOW, 205),
            egui::Stroke::new(1.0, theme::BORDER),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("◈").color(theme::MINT));
                widgets::pill(ui, label, &pill);
                action = row_icons(
                    ui,
                    &format!("Редактировать цель: {}", g.title),
                    &format!("Удалить цель: {}", g.title),
                );
            });
            ui.add_space(8.0);
            ui.label(RichText::new(&g.title).size(17.0).strong());
            if !g.body.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(&g.body).color(theme::TEXT_DIM));
            }
        });
        ui.add_space(12.0);
        action
    }

    fn cron_row(&mut self, ui: &mut egui::Ui, c: &CronRow) -> RowAction {
        let mut action = RowAction::None;
        panel_frame(
            theme::alpha(theme::SURFACE_LOW, 205),
            egui::Stroke::new(1.0, theme::BORDER),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("◈").color(theme::MINT));
                ui.label(RichText::new(&c.title).strong());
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
                    let count_text = widgets::plural(self.crons.len(), "задача", "задачи", "задач");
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
                    ScrollArea::vertical()
                        .id_salt("crons-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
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
                        });
                });
            });
    }

    pub(crate) fn modals(&mut self, ctx: &egui::Context) {
        self.new_task_modal(ctx);
        self.goal_modal(ctx);
        self.cron_modal(ctx);
        self.reason_modal(ctx);
    }

    fn new_task_modal(&mut self, ctx: &egui::Context) {
        if !self.new_task.open {
            return;
        }
        // direct/draft несовместимы с не-полной глубиной (#2372).
        if self.new_task.direct || self.new_task.draft {
            self.new_task.depth = "full".into();
        }
        let depth_on = !(self.new_task.direct || self.new_task.draft);
        let can_create = !self.new_task.title.trim().is_empty();
        let outcome = widgets::modal_window(
            ctx,
            "Новая задача",
            &mut self.new_task.open,
            640.0,
            |ui, out| {
                field(ui, "Название", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_task.title)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                ui.columns(2, |cols| {
                    field(&mut cols[0], "Тип", |ui, lab| {
                        enum_combo_w(
                            ui,
                            "new_task_kind",
                            &mut self.new_task.kind,
                            &KIND_OPTIONS,
                            280.0,
                            Some(lab),
                        );
                    });
                    field(&mut cols[1], "Глубина", |ui, lab| {
                        ui.add_enabled_ui(depth_on, |ui| {
                            enum_combo_w(
                                ui,
                                "new_task_depth",
                                &mut self.new_task.depth,
                                &DEPTH_OPTIONS,
                                280.0,
                                Some(lab),
                            );
                        });
                    });
                });
                ui.columns(3, |cols| {
                    field(&mut cols[0], "Приоритет", |ui, lab| {
                        enum_combo_w(
                            ui,
                            "new_task_priority",
                            &mut self.new_task.priority,
                            &PRIORITY_OPTIONS,
                            180.0,
                            Some(lab),
                        );
                    });
                    field(&mut cols[1], "Сложность", |ui, lab| {
                        enum_combo_w(
                            ui,
                            "new_task_complexity",
                            &mut self.new_task.complexity,
                            &COMPLEXITY_OPTIONS,
                            180.0,
                            Some(lab),
                        );
                    });
                    field(&mut cols[2], "Автомерж", |ui, lab| {
                        let mut am = if self.new_task.automerge {
                            "да"
                        } else {
                            "нет"
                        }
                        .to_string();
                        enum_combo_w(
                            ui,
                            "new_task_automerge",
                            &mut am,
                            &[("да", "да"), ("нет", "нет")],
                            180.0,
                            Some(lab),
                        );
                        self.new_task.automerge = am == "да";
                    });
                });
                ui.checkbox(&mut self.new_task.direct, "Прямая задача (сразу в работе)");
                ui.checkbox(
                    &mut self.new_task.draft,
                    "Черновик (вне пайплайна до подъёма владельцем)",
                );
                ui.add_space(12.0);
                field(ui, "Постановка", |ui, lab| {
                    ui.add_sized(
                        [ui.available_width(), 180.0],
                        egui::TextEdit::multiline(&mut self.new_task.statement)
                            .font(egui::FontId::monospace(13.0))
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Итог", |ui, lab| {
                    ui.add_sized(
                        [ui.available_width(), 90.0],
                        egui::TextEdit::multiline(&mut self.new_task.result)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                widgets::modal_footer(
                    ui,
                    out,
                    "Создать задачу",
                    Some("Создать"),
                    can_create,
                    |_| {},
                );
            },
        );
        if outcome.primary && can_create {
            self.save_pending = Some(SaveKind::NewTask);
            self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/tasks", self.project),
                serde_json::json!({ "title": self.new_task.title, "statement": self.new_task.statement, "result": self.new_task.result, "kind": self.new_task.kind, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "depth": self.new_task.depth, "automerge": self.new_task.automerge, "direct": self.new_task.direct, "draft": self.new_task.draft }));
        }
    }

    fn goal_modal(&mut self, ctx: &egui::Context) {
        if !self.goal_modal.open {
            return;
        }
        let editing = self.goal_modal.id.is_some();
        let title = if editing {
            "Редактировать цель"
        } else {
            "Новая цель"
        };
        let mut delete_clicked = false;
        let outcome =
            widgets::modal_window(ctx, title, &mut self.goal_modal.open, 640.0, |ui, out| {
                field(ui, "Статус", |ui, lab| {
                    enum_combo_w(
                        ui,
                        "goal_status",
                        &mut self.goal_modal.status,
                        &[("open", "В работе"), ("closed", "Достигнута")],
                        592.0,
                        Some(lab),
                    );
                });
                field(ui, "Название", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.goal_modal.title)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Описание", |ui, lab| {
                    ui.add_sized(
                        [ui.available_width(), 120.0],
                        egui::TextEdit::multiline(&mut self.goal_modal.body)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                let id = self.goal_modal.id;
                widgets::modal_footer(ui, out, "Сохранить", None, true, |ui| {
                    if id.is_some() && widgets::danger_button(ui, "Удалить цель", None) {
                        delete_clicked = true;
                    }
                });
            });
        if delete_clicked {
            if let Some(id) = self.goal_modal.id {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/projects/{}/goals/{id}", self.project),
                    serde_json::json!({}),
                );
            }
            self.goal_modal.open = false;
        } else if outcome.primary {
            self.save_pending = Some(SaveKind::Goal);
            match self.goal_modal.id {
                Some(id) => self.api.spawn_send(self.tx(), "PATCH".into(), format!("/api/projects/{}/goals/{id}", self.project),
                    serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
                None => self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/goals", self.project),
                    serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
            }
        }
    }

    fn cron_modal(&mut self, ctx: &egui::Context) {
        if !self.cron_modal.open {
            return;
        }
        let editing = self.cron_modal.editing;
        let title = if editing {
            "Редактировать задачу"
        } else {
            "Новая задача расписания"
        };
        let mut delete_clicked = false;
        let outcome =
            widgets::modal_window(ctx, title, &mut self.cron_modal.open, 640.0, |ui, out| {
                field(ui, "Название", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cron_modal.title)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Крон", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cron_modal.schedule)
                            .font(egui::FontId::monospace(13.0))
                            .hint_text("cron-expr, интервал 30m, daily 09:00")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                if !self.cron_modal.editing {
                    field(ui, "Имя", |ui, lab| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cron_modal.name)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(lab);
                    });
                }
                ui.columns(2, |cols| {
                    field(&mut cols[0], "Проект", |ui, lab| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cron_modal.project)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(lab);
                    });
                    field(&mut cols[1], "Агент", |ui, lab| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cron_modal.agent)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(lab);
                    });
                });
                field(ui, "Инструкция", |ui, lab| {
                    ui.add_sized(
                        [ui.available_width(), 120.0],
                        egui::TextEdit::multiline(&mut self.cron_modal.body)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                widgets::modal_footer(ui, out, "Сохранить", None, true, |ui| {
                    if editing && widgets::danger_button(ui, "Удалить", None) {
                        delete_clicked = true;
                    }
                });
            });
        if delete_clicked {
            self.api.spawn_send(
                self.tx(),
                "DELETE".into(),
                format!("/api/crons/{}", self.cron_modal.name),
                serde_json::json!({}),
            );
            self.cron_modal.open = false;
        } else if outcome.primary {
            self.save_pending = Some(SaveKind::Cron);
            let body = serde_json::json!({ "name": self.cron_modal.name, "title": self.cron_modal.title, "schedule": self.cron_modal.schedule, "project": self.cron_modal.project, "agent": self.cron_modal.agent, "body": self.cron_modal.body });
            if self.cron_modal.editing {
                self.api.spawn_send(
                    self.tx(),
                    "PATCH".into(),
                    format!("/api/crons/{}", self.cron_modal.name),
                    body,
                );
            } else {
                self.api
                    .spawn_send(self.tx(), "POST".into(), "/api/crons".into(), body);
            }
        }
    }

    fn reason_modal(&mut self, ctx: &egui::Context) {
        if !self.reason_modal.open {
            return;
        }
        let title = match self.reason_modal.action.as_str() {
            "delete" => "Удалить задачу?",
            a if a.starts_with("status:") => "Причина выхода из Needs attention",
            _ => "Вернуть в работу",
        };
        let outcome =
            widgets::modal_window(ctx, title, &mut self.reason_modal.open, 560.0, |ui, out| {
                field(ui, "Укажите причину", |ui, _lab| {
                    ui.add_sized(
                        [ui.available_width(), 110.0],
                        egui::TextEdit::multiline(&mut self.reason_modal.reason)
                            .desired_width(f32::INFINITY),
                    )
                    .accessible_name("Причина");
                });
                widgets::modal_footer(ui, out, "Подтвердить", None, true, |_| {});
            });
        if outcome.primary {
            self.save_pending = Some(SaveKind::Reason);
            if let Some(target) = self.reason_modal.action.strip_prefix("status:") {
                let target = target.to_string();
                self.api.spawn_send(
                    self.tx(),
                    "PATCH".into(),
                    format!("/api/tasks/{}", self.reason_modal.number),
                    serde_json::json!({
                        "status": target,
                        "owner_answer": self.reason_modal.reason,
                    }),
                );
            } else if self.reason_modal.action == "delete" {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/tasks/{}", self.reason_modal.number),
                    serde_json::json!({}),
                );
            } else {
                let path = format!(
                    "/api/tasks/{}/{}",
                    self.reason_modal.number, self.reason_modal.action
                );
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    path,
                    serde_json::json!({ "reason": self.reason_modal.reason }),
                );
            }
        }
    }
}

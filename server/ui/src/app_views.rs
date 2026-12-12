//! Цели, расписание и модалки (#1531 С7).

use super::app::{
    enum_combo, App, CronModal, GoalModal, SaveKind, COMPLEXITY_OPTIONS, DEPTH_OPTIONS,
    KIND_OPTIONS, PRIORITY_OPTIONS,
};
use crate::api::{CronRow, GoalRow};
use crate::theme;
use egui::{RichText, ScrollArea};

enum RowAction {
    None,
    Edit,
    Delete,
}

fn fmt_ms(ms: Option<i64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(v) => format!("{v}"),
    }
}

impl App {
    pub(crate) fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("＋ Цель").clicked() {
                        self.goal_modal = GoalModal {
                            open: true,
                            id: None,
                            title: String::new(),
                            body: String::new(),
                            status: "open".into(),
                        };
                    }
                });
                ScrollArea::vertical()
                    .id_salt("goals-scroll")
                    .show(ui, |ui| {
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
    }

    fn goal_row(&mut self, ui: &mut egui::Ui, g: &GoalRow) -> RowAction {
        let label = if g.status == "closed" {
            "Достигнута"
        } else {
            "В работе"
        };
        let mut action = RowAction::None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("#{} {}", g.id, g.title)).strong());
            ui.label(RichText::new(label).color(theme::TEXT_DIM));
            // Иконки на экране прежние, доступные имена уникальны (#2371):
            // голые «✎»/«🗑» у каждой строки не различимы для дерева.
            if ui
                .button("✎")
                .accessible_name(format!("Редактировать цель: {}", g.title))
                .clicked()
            {
                action = RowAction::Edit;
            }
            if ui
                .button("🗑")
                .accessible_name(format!("Удалить цель: {}", g.title))
                .clicked()
            {
                action = RowAction::Delete;
            }
        });
        if !g.body.is_empty() {
            ui.label(&g.body);
        }
        ui.separator();
        action
    }

    fn cron_row(&mut self, ui: &mut egui::Ui, c: &CronRow) -> RowAction {
        let mut action = RowAction::None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&c.title).strong());
            ui.label(
                RichText::new(format!("{} · {}", c.schedule, c.project))
                    .color(theme::TEXT_DIM)
                    .monospace(),
            );
            if ui
                .button("✎")
                .accessible_name(format!("Редактировать расписание: {}", c.title))
                .clicked()
            {
                action = RowAction::Edit;
            }
            if ui
                .button("🗑")
                .accessible_name(format!("Удалить расписание: {}", c.title))
                .clicked()
            {
                action = RowAction::Delete;
            }
        });
        ui.label(
            RichText::new(format!(
                "последний: {} · следующий: {}",
                fmt_ms(c.last_fire_ms),
                fmt_ms(c.next_fire_ms)
            ))
            .color(theme::TEXT_DIM)
            .small(),
        );
        ui.separator();
        action
    }

    pub(crate) fn schedule_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                if ui.button("＋ Расписание").clicked() {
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
                    .show(ui, |ui| {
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
    }

    pub(crate) fn modals(&mut self, ctx: &egui::Context) {
        self.new_task_modal(ctx);
        self.goal_modal(ctx);
        self.cron_modal(ctx);
        self.reason_modal(ctx);
    }

    fn new_task_modal(&mut self, ctx: &egui::Context) {
        if self.new_task.open {
            let mut open_new_task = self.new_task.open;
            // Большое окно без сворачивания (#2368): поля — выпадашки,
            // значения строго типизированы на сервере.
            egui::Window::new("Новая задача")
                .open(&mut open_new_task)
                .collapsible(false)
                .default_width(560.0)
                .default_height(640.0)
                .show(ctx, |ui| {
                    ui.set_max_width(560.0);
                    let title_label = ui.label("Название");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_task.title)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(title_label.id);
                    ui.add_space(8.0);
                    let kind_label = ui.label("Тип");
                    enum_combo(ui, "new_task_kind", &mut self.new_task.kind, &KIND_OPTIONS, Some(kind_label.id));
                    ui.add_space(8.0);
                    let priority_label = ui.label("Приоритет");
                    enum_combo(
                        ui,
                        "new_task_priority",
                        &mut self.new_task.priority,
                        &PRIORITY_OPTIONS,
                        Some(priority_label.id),
                    );
                    ui.add_space(8.0);
                    let complexity_label = ui.label("Сложность");
                    enum_combo(
                        ui,
                        "new_task_complexity",
                        &mut self.new_task.complexity,
                        &COMPLEXITY_OPTIONS,
                        Some(complexity_label.id),
                    );
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.new_task.direct, "Прямая задача (сразу в работе)");
                    ui.checkbox(
                        &mut self.new_task.draft,
                        "Черновик (вне пайплайна до подъёма владельцем)",
                    );
                    ui.add_space(8.0);
                    let depth_label = ui.label("Глубина");
                    // direct/draft несовместимы с не-полной глубиной (#2372).
                    if self.new_task.direct || self.new_task.draft {
                        self.new_task.depth = "full".into();
                    }
                    let depth_on = !(self.new_task.direct || self.new_task.draft);
                    ui.add_enabled_ui(depth_on, |ui| {
                        enum_combo(ui, "new_task_depth", &mut self.new_task.depth, &DEPTH_OPTIONS, Some(depth_label.id));
                    });
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.new_task.automerge, "Автомерж");
                    ui.add_space(8.0);
                    let statement_label = ui.label("Постановка");
                    ui.add_sized(
                        [ui.available_width(), 180.0],
                        egui::TextEdit::multiline(&mut self.new_task.statement)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(statement_label.id);
                    ui.add_space(8.0);
                    let result_label = ui.label("Итог");
                    ui.add_sized(
                        [ui.available_width(), 120.0],
                        egui::TextEdit::multiline(&mut self.new_task.result)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(result_label.id);
                    ui.add_space(12.0);
                    let can_create = !self.new_task.title.trim().is_empty();
                    if ui
                        .add_enabled(can_create, egui::Button::new("Создать"))
                        .clicked()
                    {
                        self.save_pending = Some(SaveKind::NewTask);
                        self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/tasks", self.project),
                            serde_json::json!({ "title": self.new_task.title, "statement": self.new_task.statement, "result": self.new_task.result, "kind": self.new_task.kind, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "depth": self.new_task.depth, "automerge": self.new_task.automerge, "direct": self.new_task.direct, "draft": self.new_task.draft }));
                    }
                });
            self.new_task.open = open_new_task;
        }
    }

    fn goal_modal(&mut self, ctx: &egui::Context) {
        if self.goal_modal.open {
            let mut open_goal_modal = self.goal_modal.open;
            egui::Window::new("Цель").open(&mut open_goal_modal).collapsible(false).show(ctx, |ui| {
                    let title_label = ui.label("Название");
                    ui.text_edit_singleline(&mut self.goal_modal.title).labelled_by(title_label.id);
                    let body_label = ui.label("Описание");
                    ui.text_edit_multiline(&mut self.goal_modal.body).labelled_by(body_label.id);
                    let status_label = ui.label("Статус");
                    egui::ComboBox::from_id_salt("goal_status").selected_text(self.goal_modal.status.clone()).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.goal_modal.status, "open".to_string(), "В работе");
                        ui.selectable_value(&mut self.goal_modal.status, "closed".to_string(), "Достигнута");
                    }).response.labelled_by(status_label.id);
                    if ui.button("Сохранить").clicked() {
                        self.save_pending = Some(SaveKind::Goal);
                        match self.goal_modal.id {
                            Some(id) => self.api.spawn_send(self.tx(), "PATCH".into(), format!("/api/projects/{}/goals/{id}", self.project),
                                serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
                            None => self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/goals", self.project),
                                serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
                        }
                    }
                });
            self.goal_modal.open = open_goal_modal;
        }
    }

    fn cron_modal(&mut self, ctx: &egui::Context) {
        if self.cron_modal.open {
            let mut open_cron_modal = self.cron_modal.open;
            egui::Window::new("Расписание").open(&mut open_cron_modal).collapsible(false).show(ctx, |ui| {
                    if !self.cron_modal.editing {
                        let name_label = ui.label("Имя");
                        ui.text_edit_singleline(&mut self.cron_modal.name).labelled_by(name_label.id);
                    }
                    let title_label = ui.label("Название");
                    ui.text_edit_singleline(&mut self.cron_modal.title).labelled_by(title_label.id);
                    let schedule_label = ui.label("Расписание (cron-expr, интервал 30m, daily 09:00)");
                    ui.text_edit_singleline(&mut self.cron_modal.schedule).labelled_by(schedule_label.id);
                    let project_label = ui.label("Проект");
                    ui.text_edit_singleline(&mut self.cron_modal.project).labelled_by(project_label.id);
                    let agent_label = ui.label("Агент");
                    ui.text_edit_singleline(&mut self.cron_modal.agent).labelled_by(agent_label.id);
                    let body_label = ui.label("Инструкция");
                    ui.text_edit_multiline(&mut self.cron_modal.body).labelled_by(body_label.id);
                    if ui.button("Сохранить").clicked() {
                        self.save_pending = Some(SaveKind::Cron);
                        let body = serde_json::json!({ "name": self.cron_modal.name, "title": self.cron_modal.title, "schedule": self.cron_modal.schedule, "project": self.cron_modal.project, "agent": self.cron_modal.agent, "body": self.cron_modal.body });
                        if self.cron_modal.editing {
                            self.api.spawn_send(self.tx(), "PATCH".into(), format!("/api/crons/{}", self.cron_modal.name), body);
                        } else {
                            self.api.spawn_send(self.tx(), "POST".into(), "/api/crons".into(), body);
                        }
                    }
                });
            self.cron_modal.open = open_cron_modal;
        }
    }

    fn reason_modal(&mut self, ctx: &egui::Context) {
        if self.reason_modal.open {
            let title = match self.reason_modal.action.as_str() {
                "delete" => "Удалить задачу?",
                a if a.starts_with("status:") => "Причина выхода из Needs attention",
                _ => "Причина возврата в работу",
            };
            let mut open_reason_modal = self.reason_modal.open;
            egui::Window::new(title)
                .open(&mut open_reason_modal)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.text_edit_multiline(&mut self.reason_modal.reason)
                        .accessible_name("Причина");
                    if ui.button("Подтвердить").clicked() {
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
                });
            self.reason_modal.open = open_reason_modal;
        }
    }
}

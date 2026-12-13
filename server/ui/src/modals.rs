//! Модалки (#2370): единым chrome `modal_window`, поля — `labelled_by`.

use super::app::{
    enum_combo_w, App, ComboCfg, SaveKind, COMPLEXITY_OPTIONS, DEPTH_OPTIONS, KIND_OPTIONS,
    PRIORITY_OPTIONS,
};
use crate::widgets;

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
        // Занятость attach-полей блокирует сабмит (ревью Common-1):
        // иначе ids ещё пуст, а модалка уже закрылась с потерей вложения.
        let can_create = !self.new_task.title.trim().is_empty()
            && !self.new_task.attach_statement.is_busy()
            && !self.new_task.attach_result.is_busy();
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::NewStatement);
        let outcome = widgets::modal_window(
            ctx,
            "Новая задача",
            &mut self.new_task.open,
            640.0,
            |ui, _out| {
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
                            ComboCfg {
                                id: "new_task_kind",
                                width: 280.0,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.kind,
                            &KIND_OPTIONS,
                        );
                    });
                    field(&mut cols[1], "Глубина", |ui, lab| {
                        ui.add_enabled_ui(depth_on, |ui| {
                            enum_combo_w(
                                ui,
                                ComboCfg {
                                    id: "new_task_depth",
                                    width: 280.0,
                                    label_id: Some(lab),
                                },
                                &mut self.new_task.depth,
                                &DEPTH_OPTIONS,
                            );
                        });
                    });
                });
                ui.columns(3, |cols| {
                    field(&mut cols[0], "Приоритет", |ui, lab| {
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_priority",
                                width: 180.0,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.priority,
                            &PRIORITY_OPTIONS,
                        );
                    });
                    field(&mut cols[1], "Сложность", |ui, lab| {
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_complexity",
                                width: 180.0,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.complexity,
                            &COMPLEXITY_OPTIONS,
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
                            ComboCfg {
                                id: "new_task_automerge",
                                width: 180.0,
                                label_id: Some(lab),
                            },
                            &mut am,
                            &[("да", "да"), ("нет", "нет")],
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
                field(ui, "Постановка", |ui, _lab| {
                    crate::attach::attach_field_widget(
                        ui,
                        &mut self.new_task.statement,
                        &mut self.new_task.attach_statement,
                        &mut self.attach_focus,
                        crate::attach::AttachTarget::NewStatement,
                        &attach_ctx,
                        crate::attach::AttachFieldCfg {
                            hint: "",
                            rows: 5,
                            height: Some(180.0),
                        },
                    );
                });
                field(ui, "Итог", |ui, _lab| {
                    crate::attach::attach_field_widget(
                        ui,
                        &mut self.new_task.result,
                        &mut self.new_task.attach_result,
                        &mut self.attach_focus,
                        crate::attach::AttachTarget::NewResult,
                        &attach_ctx,
                        crate::attach::AttachFieldCfg {
                            hint: "",
                            rows: 3,
                            height: Some(90.0),
                        },
                    );
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Создать задачу",
                        primary_name: Some("Создать"),
                        primary_enabled: can_create,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can_create {
            self.save_pending = Some(SaveKind::NewTask);
            let mut payload = serde_json::json!({ "title": self.new_task.title, "statement": self.new_task.statement, "result": self.new_task.result, "kind": self.new_task.kind, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "depth": self.new_task.depth, "automerge": self.new_task.automerge, "direct": self.new_task.direct, "draft": self.new_task.draft });
            let mut ids = self.new_task.attach_statement.ids();
            ids.extend(self.new_task.attach_result.ids());
            if !ids.is_empty() {
                payload["attachment_ids"] = serde_json::json!(ids);
            }
            self.api.spawn_send(
                self.tx(),
                "POST".into(),
                format!("/api/projects/{}/tasks", self.project),
                payload,
            );
        }
    }

    fn goal_modal(&mut self, ctx: &egui::Context) {
        if !self.goal_modal.open {
            return;
        }
        let editing = self.goal_modal.id.is_some();
        let attach_busy = self.goal_modal.attach.is_busy();
        let title = if editing {
            "Редактировать цель"
        } else {
            "Новая цель"
        };
        let mut delete_clicked = false;
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::GoalBody);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.goal_modal.open,
            640.0,
            |ui, _out| {
                field(ui, "Статус", |ui, lab| {
                    enum_combo_w(
                        ui,
                        ComboCfg {
                            id: "goal_status",
                            width: 592.0,
                            label_id: Some(lab),
                        },
                        &mut self.goal_modal.status,
                        &[("open", "В работе"), ("closed", "Достигнута")],
                    );
                });
                field(ui, "Название", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.goal_modal.title)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Описание", |ui, _lab| {
                    crate::attach::attach_field_widget(
                        ui,
                        &mut self.goal_modal.body,
                        &mut self.goal_modal.attach,
                        &mut self.attach_focus,
                        crate::attach::AttachTarget::GoalBody,
                        &attach_ctx,
                        crate::attach::AttachFieldCfg {
                            hint: "",
                            rows: 4,
                            height: Some(120.0),
                        },
                    );
                });
            },
            |ui, out| {
                let id = self.goal_modal.id;
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сохранить",
                        primary_name: None,
                        primary_enabled: !attach_busy,
                    },
                    |ui| {
                        if id.is_some() && widgets::danger_button(ui, "Удалить цель", None)
                        {
                            delete_clicked = true;
                        }
                    },
                );
            },
        );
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
        let attach_busy = self.cron_modal.attach.is_busy();
        let title = if editing {
            "Редактировать задачу"
        } else {
            "Новая задача расписания"
        };
        let mut delete_clicked = false;
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::CronBody);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.cron_modal.open,
            640.0,
            |ui, _out| {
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
                field(ui, "Инструкция", |ui, _lab| {
                    crate::attach::attach_field_widget(
                        ui,
                        &mut self.cron_modal.body,
                        &mut self.cron_modal.attach,
                        &mut self.attach_focus,
                        crate::attach::AttachTarget::CronBody,
                        &attach_ctx,
                        crate::attach::AttachFieldCfg {
                            hint: "",
                            rows: 4,
                            height: Some(120.0),
                        },
                    );
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сохранить",
                        primary_name: None,
                        primary_enabled: !attach_busy,
                    },
                    |ui| {
                        if editing && widgets::danger_button(ui, "Удалить", None) {
                            delete_clicked = true;
                        }
                    },
                );
            },
        );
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
        let picker_ready =
            self.reason_modal.action != "status:" || !self.reason_modal.target.is_empty();
        let attach_busy = self.reason_modal.attach.is_busy();
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::Reason);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.reason_modal.open,
            560.0,
            |ui, _out| {
                // Пикер стадии (#2409): NA без prev_status — выбор из
                // resume-набора внутри модалки, а не девяти кнопок в шапке.
                if self.reason_modal.action == "status:" {
                    field(ui, "Стадия возврата", |ui, _lab| {
                        for to in crate::card::resume_targets() {
                            let name = crate::card::status_name(to);
                            if ui
                                .selectable_label(
                                    self.reason_modal.target == name,
                                    crate::app_board::status_label(name),
                                )
                                .clicked()
                            {
                                self.reason_modal.target = name.to_string();
                            }
                        }
                    });
                }
                field(ui, "Укажите причину", |ui, _lab| {
                    crate::attach::attach_field_widget(
                        ui,
                        &mut self.reason_modal.reason,
                        &mut self.reason_modal.attach,
                        &mut self.attach_focus,
                        crate::attach::AttachTarget::Reason,
                        &attach_ctx,
                        crate::attach::AttachFieldCfg {
                            hint: "",
                            rows: 4,
                            height: Some(110.0),
                        },
                    );
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Подтвердить",
                        primary_name: None,
                        // Пикер без выбранной стадии не подтверждается (#2409);
                        // picker_ready — снимок до отрисовки тела, кнопка
                        // догонит выбранную стадию следующим кадром.
                        primary_enabled: picker_ready && !attach_busy,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary {
            self.save_pending = Some(SaveKind::Reason);
            if let Some(raw_target) = self.reason_modal.action.strip_prefix("status:") {
                let target = if raw_target.is_empty() {
                    self.reason_modal.target.clone()
                } else {
                    raw_target.to_string()
                };
                let mut payload = serde_json::json!({
                    "status": target,
                    "owner_answer": self.reason_modal.reason,
                });
                let ids = self.reason_modal.attach.ids();
                if !ids.is_empty() {
                    payload["attachment_ids"] = serde_json::json!(ids);
                }
                self.api.spawn_send(
                    self.tx(),
                    "PATCH".into(),
                    format!("/api/tasks/{}", self.reason_modal.number),
                    payload,
                );
            } else if self.reason_modal.action == "delete" {
                // Причина удаления — комментарий владельца (#2395);
                // вложения линкует обработчик delete (ревью Common-2).
                let mut payload = serde_json::json!({ "reason": self.reason_modal.reason });
                let ids = self.reason_modal.attach.ids();
                if !ids.is_empty() {
                    payload["attachment_ids"] = serde_json::json!(ids);
                }
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/tasks/{}", self.reason_modal.number),
                    payload,
                );
            } else {
                let path = format!(
                    "/api/tasks/{}/{}",
                    self.reason_modal.number, self.reason_modal.action
                );
                let mut payload = serde_json::json!({ "reason": self.reason_modal.reason });
                let ids = self.reason_modal.attach.ids();
                if !ids.is_empty() {
                    payload["attachment_ids"] = serde_json::json!(ids);
                }
                self.api.spawn_send(self.tx(), "POST".into(), path, payload);
            }
        }
    }
}

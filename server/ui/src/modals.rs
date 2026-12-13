//! Модалки (#2370): единым chrome `modal_window`, поля — `labelled_by`.

use super::app::{
    enum_combo_w, App, ComboCfg, SaveKind, COMPLEXITY_OPTIONS, DEPTH_OPTIONS, KIND_OPTIONS,
    PRIORITY_OPTIONS,
};
use crate::fields::{enum_field, field, panel_checkbox, text_combo, text_field, EnumFieldCfg};
use crate::widgets;

impl App {
    pub(crate) fn modals(&mut self, ctx: &egui::Context) {
        self.new_task_modal(ctx);
        self.goal_modal(ctx);
        self.cron_modal(ctx);
        self.reason_modal(ctx);
        self.connection_register_modal(ctx);
        self.connection_delete_modal(ctx);
    }

    fn connection_register_modal(&mut self, ctx: &egui::Context) {
        if !self.connection_modal.open {
            return;
        }
        if self.registered_secret.is_some() {
            self.connection_registered_modal(ctx);
            return;
        }
        let can_register = !self
            .connection_modal
            .redirect_uris
            .lines()
            .all(|l| l.trim().is_empty())
            && self.save_pending.is_none();
        let outcome = widgets::modal_window(
            ctx,
            "Новое подключение",
            &mut self.connection_modal.open,
            560.0,
            |ui, _out| {
                if let Some(err) = &self.connection_error {
                    ui.label(egui::RichText::new(err.clone()).color(crate::theme::ERROR));
                    ui.add_space(12.0);
                }
                text_field(ui, "Название", &mut self.connection_modal.name, false, true);
                field(
                    ui,
                    "Адреса переадресации (по одному в строке)",
                    |ui, lab| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.connection_modal.redirect_uris)
                                .font(egui::FontId::monospace(13.0))
                                .hint_text("https://example.com/callback")
                                .desired_width(f32::INFINITY)
                                .desired_rows(3),
                        )
                        .labelled_by(lab);
                    },
                );
                text_field(
                    ui,
                    "Скоупы (необязательно)",
                    &mut self.connection_modal.scopes,
                    true,
                    true,
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Зарегистрировать",
                        primary_name: None,
                        primary_enabled: can_register,
                        danger_primary: false,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can_register {
            self.save_pending = Some(SaveKind::Connection);
            self.connection_error = None;
            let uris: Vec<String> = self
                .connection_modal
                .redirect_uris
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            let mut payload = serde_json::json!({ "redirect_uris": uris });
            let name = self.connection_modal.name.trim().to_string();
            if !name.is_empty() {
                payload["name"] = serde_json::json!(name);
            }
            let scopes = self.connection_modal.scopes.trim().to_string();
            if !scopes.is_empty() {
                payload["scopes"] = serde_json::json!(scopes);
            }
            self.api.spawn_register_connection(self.tx(), payload);
        }
        if !self.connection_modal.open {
            self.connection_error = None;
        }
    }

    /// Экран показанного секрета (#2375): секрет живёт полем App
    /// до закрытия; «Готово», Отмена, × и Escape очищают поле.
    fn connection_registered_modal(&mut self, ctx: &egui::Context) {
        let (client_id, client_secret) = self.registered_secret.clone().unwrap_or_default();
        let mut open = self.connection_modal.open;
        let outcome = widgets::modal_window(
            ctx,
            "Подключение зарегистрировано",
            &mut open,
            560.0,
            |ui, _out| {
                ui.label(
                    egui::RichText::new("Сохраните секрет — он показывается один раз.")
                        .color(crate::theme::TEXT_DIM),
                );
                ui.add_space(12.0);
                field(ui, "client_id", |ui, _lab| {
                    widgets::wrap_label(
                        ui,
                        egui::RichText::new(widgets::soft_breaks(&client_id)).monospace(),
                    );
                });
                field(ui, "client_secret", |ui, _lab| {
                    widgets::wrap_label(
                        ui,
                        egui::RichText::new(widgets::soft_breaks(&client_secret)).monospace(),
                    );
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Готово",
                        primary_name: None,
                        primary_enabled: true,
                        danger_primary: false,
                    },
                    |_| {},
                );
            },
        );
        self.connection_modal.open = open;
        if outcome.primary || !open {
            self.connection_modal.open = false;
            self.registered_secret = None;
            self.connection_modal.name.clear();
            self.connection_modal.redirect_uris.clear();
            self.connection_modal.scopes.clear();
            self.connection_error = None;
        }
    }

    fn connection_delete_modal(&mut self, ctx: &egui::Context) {
        let Some((client_id, name)) = self.delete_confirm.clone() else {
            return;
        };
        let mut open = true;
        let outcome = widgets::modal_window(
            ctx,
            "Удалить подключение",
            &mut open,
            480.0,
            |ui, _out| {
                if let Some(err) = &self.connection_error {
                    ui.label(egui::RichText::new(err.clone()).color(crate::theme::ERROR));
                    ui.add_space(12.0);
                }
                ui.label(egui::RichText::new(widgets::soft_breaks(&name)).strong());
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Токены подключения будут отозваны, восстановить нельзя.")
                        .color(crate::theme::TEXT_DIM),
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Удалить подключение",
                        primary_name: None,
                        primary_enabled: self.save_pending.is_none(),
                        danger_primary: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary {
            self.save_pending = Some(SaveKind::ConnectionDelete);
            self.connection_error = None;
            self.api.spawn_send(
                self.tx(),
                "DELETE".into(),
                format!(
                    "/api/oauth-clients/{}",
                    crate::api::percent_encode(&client_id)
                ),
                serde_json::json!({}),
            );
        } else if !open {
            self.delete_confirm = None;
            self.connection_error = None;
        }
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
                text_field(ui, "Название", &mut self.new_task.title, false, true);
                // Сетка макета (E1 #2425): Тип+Глубина+Приоритет /
                // Сложность+Автомерж.
                ui.columns(3, |cols| {
                    enum_field(
                        &mut cols[0],
                        EnumFieldCfg {
                            label: "Тип",
                            id: "new_task_kind",
                            opts: &KIND_OPTIONS,
                            enabled: true,
                        },
                        &mut self.new_task.kind,
                    );
                    enum_field(
                        &mut cols[1],
                        EnumFieldCfg {
                            label: "Глубина",
                            id: "new_task_depth",
                            opts: &DEPTH_OPTIONS,
                            enabled: depth_on,
                        },
                        &mut self.new_task.depth,
                    );
                    enum_field(
                        &mut cols[2],
                        EnumFieldCfg {
                            label: "Приоритет",
                            id: "new_task_priority",
                            opts: &PRIORITY_OPTIONS,
                            enabled: true,
                        },
                        &mut self.new_task.priority,
                    );
                });
                ui.columns(2, |cols| {
                    enum_field(
                        &mut cols[0],
                        EnumFieldCfg {
                            label: "Сложность",
                            id: "new_task_complexity",
                            opts: &COMPLEXITY_OPTIONS,
                            enabled: true,
                        },
                        &mut self.new_task.complexity,
                    );
                    field(&mut cols[1], "Автомерж", |ui, lab| {
                        let mut am = if self.new_task.automerge {
                            "да"
                        } else {
                            "нет"
                        }
                        .to_string();
                        let w = ui.available_width();
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_automerge",
                                width: w,
                                label_id: Some(lab),
                            },
                            &mut am,
                            &[("да", "да"), ("нет", "нет")],
                        );
                        self.new_task.automerge = am == "да";
                    });
                });
                ui.columns(2, |cols| {
                    panel_checkbox(
                        &mut cols[0],
                        &mut self.new_task.direct,
                        "Прямая задача (сразу в работе)",
                    );
                    panel_checkbox(
                        &mut cols[1],
                        &mut self.new_task.draft,
                        "Черновик (вне пайплайна до подъёма владельцем)",
                    );
                });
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
                            mono: false,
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
                            mono: false,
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
                        danger_primary: false,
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
        let title = crate::fields::modal_title(editing, "Новая цель", "Редактировать цель");
        let mut delete_clicked = false;
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::GoalBody);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.goal_modal.open,
            640.0,
            |ui, _out| {
                enum_field(
                    ui,
                    EnumFieldCfg {
                        label: "Статус",
                        id: "goal_status",
                        opts: &[("open", "Активна"), ("closed", "Достигнута")],
                        enabled: true,
                    },
                    &mut self.goal_modal.status,
                );
                text_field(ui, "Название", &mut self.goal_modal.title, false, true);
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
                            mono: false,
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
                        danger_primary: false,
                    },
                    |ui| {
                        if crate::icons::danger_delete_button(ui, id.is_some(), "Удалить цель")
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
        let title =
            crate::fields::modal_title(editing, "Новая задача расписания", "Редактировать задачу");
        let mut delete_clicked = false;
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::CronBody);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.cron_modal.open,
            640.0,
            |ui, _out| {
                // Порядок и виджеты макета (E3 #2421): Название+Имя,
                // Проект+Агент комбобоксами, Крон, Инструкция моноширинно.
                // Имя при редактировании неизменяемо (ключ записи) —
                // поле показывается задизейбленным, как в эталоне.
                Self::cron_title_name(
                    ui,
                    &mut self.cron_modal.title,
                    &mut self.cron_modal.name,
                    self.cron_modal.editing,
                );
                Self::cron_project_agent(
                    ui,
                    &mut self.cron_modal.project,
                    &mut self.cron_modal.agent,
                    &self.projects,
                );
                field(ui, "Крон", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cron_modal.schedule)
                            .font(egui::FontId::monospace(13.0))
                            .hint_text("cron-expr, интервал 30m, daily 09:00")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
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
                            mono: true,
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
                        danger_primary: false,
                    },
                    |ui| {
                        if crate::icons::danger_delete_button(ui, editing, "Удалить") {
                            delete_clicked = true;
                        }
                    },
                );
            },
        );
        self.submit_cron(delete_clicked, outcome.primary);
    }

    /// Пара полей крона «Название + Имя»: имя при редактировании
    /// неизменяемо (ключ записи) — поле задизейблено, как в эталоне.
    fn cron_title_name(ui: &mut egui::Ui, title: &mut String, name: &mut String, editing: bool) {
        ui.columns(2, |cols| {
            text_field(&mut cols[0], "Название", title, false, true);
            text_field(&mut cols[1], "Имя", name, true, !editing);
        });
    }

    /// Пара комбобоксов крона «Проект + Агент» (E3 #2425): проект — из
    /// API-списка, агент — доменный `Agent::ALL`/`Agent::name` без копии
    /// литералов в UI; значение вне списка text_combo подмешает первым.
    fn cron_project_agent(
        ui: &mut egui::Ui,
        project: &mut String,
        agent: &mut String,
        projects: &[crate::api::ProjectRow],
    ) {
        ui.columns(2, |cols| {
            field(&mut cols[0], "Проект", |ui, lab| {
                let w = ui.available_width();
                text_combo(
                    ui,
                    ComboCfg {
                        id: "cron_project",
                        width: w,
                        label_id: Some(lab),
                    },
                    project,
                    projects.iter().map(|p| p.name.clone()).collect(),
                );
            });
            field(&mut cols[1], "Агент", |ui, lab| {
                let w = ui.available_width();
                text_combo(
                    ui,
                    ComboCfg {
                        id: "cron_agent",
                        width: w,
                        label_id: Some(lab),
                    },
                    agent,
                    uwuwu_domain::Agent::ALL
                        .iter()
                        .map(|a| a.name().to_string())
                        .collect(),
                );
            });
        });
    }

    /// Исход модалки крона: удаление записи или сохранение (PATCH/POST).
    fn submit_cron(&mut self, delete_clicked: bool, primary: bool) {
        if delete_clicked {
            self.api.spawn_send(
                self.tx(),
                "DELETE".into(),
                format!("/api/crons/{}", self.cron_modal.name),
                serde_json::json!({}),
            );
            self.cron_modal.open = false;
        } else if primary {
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
        let delete = self.reason_modal.action == "delete";
        let title = self.reason_title();
        let title = title.as_str();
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
                if self.reason_modal.action == "status:" {
                    Self::reason_picker(ui, &mut self.reason_modal.target);
                }
                if delete {
                    let card_title = self.card.as_ref().map(|c| c.title.clone());
                    Self::reason_delete_card(ui, card_title.as_deref());
                }
                field(
                    ui,
                    if delete {
                        "Причина удаления"
                    } else {
                        "Укажите причину"
                    },
                    |ui, _lab| {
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
                                mono: false,
                            },
                        );
                    },
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        // E4 #2425: удаление — красная кнопка с именем
                        // действия, прочие причины — mint-подтверждение.
                        primary_text: if delete {
                            "Удалить задачу"
                        } else {
                            "Подтвердить"
                        },
                        primary_name: None,
                        danger_primary: delete,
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
            self.submit_reason();
        }
    }

    /// Заголовок модалки причины по действию: удаление — с номером (E4).
    fn reason_title(&self) -> String {
        match self.reason_modal.action.as_str() {
            "delete" => format!("Удалить задачу №{}", self.reason_modal.number),
            a if a.starts_with("status:") => "Причина выхода из Needs attention".to_string(),
            _ => "Вернуть в работу".to_string(),
        }
    }

    /// Пикер стадии (#2409): NA без prev_status — выбор из resume-набора
    /// внутри модалки, а не девяти кнопок в шапке. Ассоциированная
    /// функция с полевым аргументом: тело модалки держит заимствование
    /// `reason_modal.open`, и метод `&mut self` там недоступен.
    fn reason_picker(ui: &mut egui::Ui, target: &mut String) {
        field(ui, "Стадия возврата", |ui, _lab| {
            for to in crate::card::resume_targets() {
                let name = crate::card::status_name(to);
                if ui
                    .selectable_label(*target == name, crate::app_board::status_label(name))
                    .clicked()
                {
                    *target = name.to_string();
                }
            }
        });
    }

    /// Название удаляемой задачи над причиной (E4 #2421): плашка под
    /// заголовком модалки.
    fn reason_delete_card(ui: &mut egui::Ui, title: Option<&str>) {
        if let Some(title) = title {
            egui::Frame::new()
                .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                .corner_radius(egui::CornerRadius::same(4))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(title).color(crate::theme::TEXT_DIM));
                });
            ui.add_space(12.0);
        }
    }

    /// Отправка подтверждённой причины по действию модалки.
    fn submit_reason(&mut self) {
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

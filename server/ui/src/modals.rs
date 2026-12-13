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

/// Комбобокс со списком известных значений (E3 #2421: проект/агент
/// расписания — выбор, а не свободный текст); текущее значение вне
/// списка подмешивается первым, чтобы поле не теряло смысл.
fn text_combo(ui: &mut egui::Ui, cfg: ComboCfg, value: &mut String, mut options: Vec<String>) {
    if !options.contains(value) {
        options.insert(0, value.clone());
    }
    let selected = options
        .iter()
        .find(|o| *o == value.as_str())
        .cloned()
        .unwrap_or_else(|| value.clone());
    let resp = egui::ComboBox::from_id_salt(cfg.id)
        .selected_text(selected)
        .width(cfg.width)
        .show_ui(ui, |ui| {
            for opt in &options {
                ui.selectable_value(value, opt.clone(), opt.clone());
            }
        })
        .response;
    if let Some(lab) = cfg.label_id {
        resp.labelled_by(lab);
    }
}

/// Чекбокс-панель макета (E1 #2425): рамка на две колонки, белый
/// квадрат вместо тёмного egui — локальный стиль только внутри панели.
fn panel_checkbox(ui: &mut egui::Ui, value: &mut bool, label: &str) {
    egui::Frame::new()
        .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
        .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.scope(|ui| {
                let st = ui.style_mut();
                for w in [
                    &mut st.visuals.widgets.inactive,
                    &mut st.visuals.widgets.hovered,
                ] {
                    w.bg_fill = crate::theme::TEXT;
                    w.weak_bg_fill = crate::theme::TEXT;
                    w.corner_radius = egui::CornerRadius::same(2);
                }
                ui.checkbox(value, label);
            });
        });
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
        let can_create = !self.new_task.title.trim().is_empty();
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
                // Сетка макета (E1 #2425): Тип+Глубина+Приоритет /
                // Сложность+Автомерж.
                ui.columns(3, |cols| {
                    field(&mut cols[0], "Тип", |ui, lab| {
                        let w = ui.available_width();
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_kind",
                                width: w,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.kind,
                            &KIND_OPTIONS,
                        );
                    });
                    field(&mut cols[1], "Глубина", |ui, lab| {
                        ui.add_enabled_ui(depth_on, |ui| {
                            let w = ui.available_width();
                            enum_combo_w(
                                ui,
                                ComboCfg {
                                    id: "new_task_depth",
                                    width: w,
                                    label_id: Some(lab),
                                },
                                &mut self.new_task.depth,
                                &DEPTH_OPTIONS,
                            );
                        });
                    });
                    field(&mut cols[2], "Приоритет", |ui, lab| {
                        let w = ui.available_width();
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_priority",
                                width: w,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.priority,
                            &PRIORITY_OPTIONS,
                        );
                    });
                });
                ui.columns(2, |cols| {
                    field(&mut cols[0], "Сложность", |ui, lab| {
                        let w = ui.available_width();
                        enum_combo_w(
                            ui,
                            ComboCfg {
                                id: "new_task_complexity",
                                width: w,
                                label_id: Some(lab),
                            },
                            &mut self.new_task.complexity,
                            &COMPLEXITY_OPTIONS,
                        );
                    });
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
                            width: ui.available_width(),
                            label_id: Some(lab),
                        },
                        &mut self.goal_modal.status,
                        &[("open", "Активна"), ("closed", "Достигнута")],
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
            },
            |ui, out| {
                let id = self.goal_modal.id;
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сохранить",
                        primary_name: None,
                        primary_enabled: true,
                        danger_primary: false,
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
        let title = if editing {
            "Редактировать задачу"
        } else {
            "Новая задача расписания"
        };
        let mut delete_clicked = false;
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
                ui.columns(2, |cols| {
                    field(&mut cols[0], "Название", |ui, lab| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cron_modal.title)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(lab);
                    });
                    field(&mut cols[1], "Имя", |ui, lab| {
                        ui.add_enabled_ui(!self.cron_modal.editing, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.cron_modal.name)
                                    .font(egui::FontId::monospace(13.0))
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(lab);
                        });
                    });
                });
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
                            &mut self.cron_modal.project,
                            self.projects.clone(),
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
                            &mut self.cron_modal.agent,
                            // E3 #2425 (ревью плана, раунд 1): источник правды —
                            // доменный enum Agent (agent_name в usecase):
                            // 8 спавнящихся ролей. «design» не Agent (стадию
                            // ведёт developer), вымышленных имён макета нет;
                            // значение вне списка text_combo подмешает первым.
                            // Умолчание нового крона — developer (дефолт сервера).
                            [
                                "developer",
                                "plan-reviewer",
                                "code-quality-reviewer",
                                "tester",
                                "test-reviewer",
                                "dreamer",
                                "analyst",
                                "analyst-reviewer",
                            ]
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                        );
                    });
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
                field(ui, "Инструкция", |ui, lab| {
                    ui.add_sized(
                        [ui.available_width(), 120.0],
                        egui::TextEdit::multiline(&mut self.cron_modal.body)
                            .font(egui::FontId::monospace(13.0))
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сохранить",
                        primary_name: None,
                        primary_enabled: true,
                        danger_primary: false,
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
        let delete = self.reason_modal.action == "delete";
        let title = match self.reason_modal.action.as_str() {
            // E4 (#2421): заголовок удаления с номером, как в макете.
            "delete" => format!("Удалить задачу №{}", self.reason_modal.number),
            a if a.starts_with("status:") => "Причина выхода из Needs attention".to_string(),
            _ => "Вернуть в работу".to_string(),
        };
        let title = title.as_str();
        let picker_ready =
            self.reason_modal.action != "status:" || !self.reason_modal.target.is_empty();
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
                if delete {
                    // Название удаляемой задачи над причиной (E4 #2421):
                    // макет показывает его плашкой под заголовком.
                    if let Some(card) = &self.card {
                        egui::Frame::new()
                            .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                            .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(card.title.clone())
                                        .color(crate::theme::TEXT_DIM),
                                );
                            });
                        ui.add_space(12.0);
                    }
                }
                field(
                    ui,
                    if delete {
                        "Причина удаления"
                    } else {
                        "Укажите причину"
                    },
                    |ui, _lab| {
                        ui.add_sized(
                            [ui.available_width(), 110.0],
                            egui::TextEdit::multiline(&mut self.reason_modal.reason)
                                .desired_width(f32::INFINITY),
                        )
                        .accessible_name("Причина");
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
                        primary_enabled: picker_ready,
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
                    // Причина удаления — комментарий владельца (#2395).
                    serde_json::json!({ "reason": self.reason_modal.reason }),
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

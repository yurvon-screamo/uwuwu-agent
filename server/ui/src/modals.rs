//! Модалки (#2370): единым chrome `modal_window`, поля — `labelled_by`.

use super::app::{
    App, ComboCfg, SaveKind, TaskMode, COMPLEXITY_OPTIONS, DEPTH_OPTIONS, KIND_OPTIONS,
    PRIORITY_OPTIONS,
};
use crate::fields::{enum_field, field, text_combo, text_field, EnumFieldCfg, TextFieldCfg};
use crate::theme;
use crate::widgets;
use egui::RichText;

impl App {
    pub(crate) fn modals(&mut self, ctx: &egui::Context) {
        self.new_task_modal(ctx);
        self.goal_modal(ctx);
        self.cron_modal(ctx);
        self.reason_modal(ctx);
        self.wiki_modals(ctx);
        self.device_modal(ctx);
        self.device_disconnect_modal(ctx);
        self.spawn_settings_modal(ctx);
        self.connection_register_modal(ctx);
        self.connection_delete_modal(ctx);
        self.secret_modal(ctx);
        self.secret_delete_modal(ctx);
    }

    fn new_task_modal(&mut self, ctx: &egui::Context) {
        if !self.new_task.open {
            // Аккордеон «ПАРАМЕТРЫ» при следующем открытии свёрнут
            // (details эталона пересоздаётся с модалкой).
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("new_task_params_open"), false));
            return;
        }
        // Прямой/черновик режимы несовместимы с не-полной глубиной (#2372).
        if self.new_task.mode != TaskMode::Normal {
            self.new_task.depth = "full".into();
        }
        let depth_on = self.new_task.mode == TaskMode::Normal;
        // Занятость attach-поля блокирует сабмит (ревью Common-1):
        // иначе ids ещё пуст, а модалка уже закрылась с потерей вложения.
        let can_create =
            !self.new_task.title.trim().is_empty() && !self.new_task.attach_statement.is_busy();
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::NewStatement);
        let outcome = widgets::modal_window(
            ctx,
            "Новая задача",
            &mut self.new_task.open,
            768.0,
            |ui, _out| {
                text_field(
                    ui,
                    TextFieldCfg {
                        label: "Название",
                        mono: false,
                        enabled: true,
                        hint: "Название новой задачи",
                    },
                    &mut self.new_task.title,
                );
                // Порядок эталона create_task_modal (#2654 S3):
                // НАЗВАНИЕ, ПОСТАНОВКА с кнопкой «Прикрепить» в её
                // шапке, ниже — свёрнутый аккордеон «ПАРАМЕТРЫ»
                // со сводкой значений. Прежде все параметры лежали
                // развёрнутыми над Постановкой.
                ui.horizontal(|ui| {
                    widgets::field_label(ui, "Постановка");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::button::Btn::new("Прикрепить")
                            .ghost()
                            .icon(crate::button::Icon::Attach)
                            .height(28.0)
                            .show(ui)
                        {
                            self.attach_focus = Some(crate::attach::AttachTarget::NewStatement);
                            #[cfg(target_arch = "wasm32")]
                            crate::web_transport::open_file_picker(attach_ctx.tx.clone());
                        }
                    });
                });
                ui.add_space(theme::SPACE_4);
                crate::attach::attach_field_widget(
                    ui,
                    &mut self.new_task.statement,
                    &mut self.new_task.attach_statement,
                    &mut self.attach_focus,
                    crate::attach::AttachTarget::NewStatement,
                    &attach_ctx,
                    crate::attach::AttachFieldCfg {
                        hint: "Опишите задачу: контекст, цель, критерии готовности",
                        rows: 5,
                        height: Some(180.0),
                        mono: true,
                        attach_button: false,
                    },
                );
                ui.add_space(theme::SPACE_12);
                // Сводка свёрнутого аккордеона — подписи выбранных
                // значений (JS updateCreateTaskSummary эталона).
                let opt_label = |opts: &[(&str, &str)], v: &str| -> String {
                    opts.iter()
                        .find(|(val, _)| *val == v)
                        .map(|(_, label)| label.to_string())
                        .unwrap_or_else(|| v.to_string())
                };
                let mode_label = match self.new_task.mode {
                    TaskMode::Normal => "Обычная",
                    TaskMode::Direct => "Прямая",
                    TaskMode::Draft => "Черновик",
                };
                let summary = format!(
                    "{} · {} · {} · {}{} · {}",
                    opt_label(&KIND_OPTIONS, &self.new_task.kind),
                    opt_label(&DEPTH_OPTIONS, &self.new_task.depth),
                    opt_label(&PRIORITY_OPTIONS, &self.new_task.priority),
                    opt_label(&COMPLEXITY_OPTIONS, &self.new_task.complexity),
                    if self.new_task.automerge {
                        " · Автомерж"
                    } else {
                        ""
                    },
                    mode_label,
                );
                // Шапка аккордеона эталона: ПАРАМЕТРЫ + сводка
                // (LayoutJob — паттерн project_label).
                let head_job = {
                    use egui::text::{ByteIndex, LayoutSection};
                    let fmt = |color| egui::TextFormat {
                        font_id: egui::FontId::monospace(theme::TEXT_11),
                        color,
                        ..Default::default()
                    };
                    let mut job = egui::text::LayoutJob::default();
                    for (text, color) in [
                        ("ПАРАМЕТРЫ  ", theme::TEXT_DIM),
                        (summary.as_str(), theme::TEXT_DIM),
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
                // Аккордеон без анимации CollapsingHeader (#2654 S3):
                // анимация раскрытия не укладывалась в кадры
                // харнесса/cucumber (клики по карточкам мимо clip).
                // Открытость — флаг в памяти Ui по id модалки.
                let params_id = egui::Id::unique("new_task_params_open");
                let mut params_open = ui
                    .ctx()
                    .data_mut(|d| *d.get_temp_mut_or_default::<bool>(params_id));
                let mut head_atoms = egui::Atoms::new(());
                head_atoms.push_right(head_job);
                head_atoms.push_right(egui::Atom::paint(
                    egui::vec2(13.0, 13.0),
                    move |ui, args| {
                        let c = args.rect.center();
                        let w = 4.0;
                        let h = 2.6;
                        let stroke = egui::Stroke::new(1.2, args.fallback_text_color);
                        let dir = if params_open { 1.0 } else { -1.0 };
                        ui.painter().line_segment(
                            [
                                egui::pos2(c.x - w, c.y + dir * h),
                                egui::pos2(c.x, c.y - dir * h),
                            ],
                            stroke,
                        );
                        ui.painter().line_segment(
                            [
                                egui::pos2(c.x, c.y - dir * h),
                                egui::pos2(c.x + w, c.y + dir * h),
                            ],
                            stroke,
                        );
                    },
                ));
                let head_btn = egui::Button::new(head_atoms)
                    .fill(egui::Color32::TRANSPARENT)
                    .stroke(egui::Stroke::NONE);
                // Плашка аккордеона эталона: bg-surface-container-low/60
                // rounded px-3.5 py-2.5 во всю ширину тела модалки.
                let head_clicked = crate::page::card_frame(theme::SURFACE_LOW)
                    .inner_margin(theme::inset(theme::SPACE_14, theme::SPACE_10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(head_btn).clicked()
                    })
                    .inner;
                if head_clicked {
                    params_open = !params_open;
                    ui.ctx().data_mut(|d| d.insert_temp(params_id, params_open));
                }
                if params_open {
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
                        // Автомерж — чекбокс в прямоугольном контейнере
                        // эталона (#2531 S1/S6): рамка на всю ширину
                        // колонки, мятная заливка при выборе.
                        cols[1].add_space(theme::SPACE_18);
                        widgets::checkbox_row(
                            &mut cols[1],
                            &mut self.new_task.automerge,
                            "Автомерж после прохождения гейтов",
                            "Автомерж после прохождения гейтов",
                        );
                    });
                    // Режим постановки — взаимоисключающие радио-карточки (S6 #2508).
                    widgets::field_label(ui, "Режим постановки");
                    ui.add_space(theme::SPACE_4);
                    mode_cards(ui, &mut self.new_task.mode);
                }
                // Поля «Итог» при создании нет (S6 #2508): создаётся
                // пустым, заполняется на карточке задачи.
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
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can_create {
            self.save_pending = Some(SaveKind::NewTask);
            let mut payload = serde_json::json!({ "title": self.new_task.title, "statement": self.new_task.statement, "result": self.new_task.result, "kind": self.new_task.kind, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "depth": self.new_task.depth, "automerge": self.new_task.automerge, "direct": self.new_task.mode == TaskMode::Direct, "draft": self.new_task.mode == TaskMode::Draft });
            let ids = self.new_task.attach_statement.ids();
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
            672.0,
            |ui, _out| {
                // Ряд эталона goal_modal (#2654 S5): НАЗВАНИЕ широкое
                // + СТАТУС узкое (180px) в одну строку; прежде статус
                // шёл отдельной строкой над названием на всю ширину.
                ui.horizontal_top(|ui| {
                    let avail = ui.available_width();
                    let status_w = 180.0f32.min(avail * 0.4);
                    // Высота строки поля (label+control+space12 ≈ 65):
                    // аллокации с высотой 0 режутся клипом скролла тела.
                    let row_h = 68.0f32;
                    ui.allocate_ui_with_layout(
                        egui::vec2((avail - status_w - theme::SPACE_12).max(80.0), row_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            text_field(
                                ui,
                                TextFieldCfg {
                                    label: "Название",
                                    mono: false,
                                    enabled: true,
                                    hint: "Название цели",
                                },
                                &mut self.goal_modal.title,
                            );
                        },
                    );
                    ui.add_space(theme::SPACE_12);
                    ui.allocate_ui_with_layout(
                        egui::vec2(status_w, row_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            enum_field(
                                ui,
                                EnumFieldCfg {
                                    label: "Статус",
                                    id: "goal_status",
                                    opts: &[("open", "В работе"), ("closed", "Достигнута")],
                                    enabled: true,
                                },
                                &mut self.goal_modal.status,
                            );
                        },
                    );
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
                            // Высота эталона rows=8 (#2654 S5): прежде
                            // поле было вдвое ниже.
                            hint: "Описание цели",
                            rows: 8,
                            height: Some(170.0),
                            mono: false,
                            attach_button: false,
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
                        danger_outline: false,
                        show_cancel: true,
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
            crate::widgets::accordion_reset(ctx, "cron_params");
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
            672.0,
            |ui, _out| {
                // Структура эталона schedule_modal (#2654 S5):
                // НАЗВАНИЕ (широкое) + КРОН (240px) в ряд, большая
                // ИНСТРУКЦИЯ, свёрнутые «ПАРАМЕТРЫ» (Имя/Проект/Агент;
                // имя при редактировании неизменяемо — ключ записи).
                ui.horizontal_top(|ui| {
                    let avail = ui.available_width();
                    let cron_w = 240.0f32.min(avail * 0.45);
                    let row_h = 68.0f32;
                    ui.allocate_ui_with_layout(
                        egui::vec2((avail - cron_w - theme::SPACE_12).max(80.0), row_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            text_field(
                                ui,
                                TextFieldCfg {
                                    label: "Название",
                                    mono: false,
                                    enabled: true,
                                    hint: "Название задачи",
                                },
                                &mut self.cron_modal.title,
                            );
                        },
                    );
                    ui.add_space(theme::SPACE_12);
                    ui.allocate_ui_with_layout(
                        egui::vec2(cron_w, row_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            field(ui, "Крон", |ui, lab| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.cron_modal.schedule)
                                        .font(egui::FontId::monospace(theme::TEXT_13))
                                        .hint_text(
                                            egui::RichText::new(
                                                "cron-expr, интервал 30m, daily 09:00",
                                            )
                                            .color(crate::theme::TEXT_DIM),
                                        )
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(lab);
                            });
                        },
                    );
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
                            // Высота эталона rows=8 (#2654 S5).
                            hint: "Инструкция для агента по расписанию",
                            rows: 8,
                            height: Some(180.0),
                            mono: true,
                            attach_button: false,
                        },
                    );
                });
                // Сводка свёрнутых параметров эталона:
                // «имя · проект · агент».
                let summary = format!(
                    "{} · {} · {}",
                    self.cron_modal.name, self.cron_modal.project, self.cron_modal.agent
                );
                let head_job = {
                    use egui::text::{ByteIndex, LayoutSection};
                    let fmt = |color| egui::TextFormat {
                        font_id: egui::FontId::monospace(theme::TEXT_11),
                        color,
                        ..Default::default()
                    };
                    let mut job = egui::text::LayoutJob::default();
                    for (text, color) in [
                        ("ПАРАМЕТРЫ  ", theme::TEXT_DIM),
                        (summary.as_str(), theme::TEXT_DIM),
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
                if widgets::accordion_header(ui, "cron_params", head_job) {
                    ui.add_space(theme::SPACE_8);
                    ui.columns(3, |cols| {
                        text_field(
                            &mut cols[0],
                            TextFieldCfg {
                                label: "Имя",
                                mono: true,
                                enabled: !editing,
                                hint: "cron-имя",
                            },
                            &mut self.cron_modal.name,
                        );
                        field(&mut cols[1], "Проект", |ui, lab| {
                            let w = ui.available_width();
                            let projects: Vec<String> = self
                                .projects
                                .get()
                                .map(|rows| rows.iter().map(|pr| pr.name.clone()).collect())
                                .unwrap_or_default();
                            text_combo(
                                ui,
                                ComboCfg {
                                    id: "cron_project",
                                    width: w,
                                    label_id: Some(lab),
                                },
                                &mut self.cron_modal.project,
                                projects,
                            );
                        });
                        field(&mut cols[2], "Агент", |ui, lab| {
                            let w = ui.available_width();
                            text_combo(
                                ui,
                                ComboCfg {
                                    id: "cron_agent",
                                    width: w,
                                    label_id: Some(lab),
                                },
                                &mut self.cron_modal.agent,
                                uwuwu_domain::Agent::ALL
                                    .iter()
                                    .map(|a| a.name().to_string())
                                    .collect(),
                            );
                        });
                    });
                }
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
                        danger_outline: false,
                        show_cancel: true,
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
        let close = self.reason_modal.action == "close";
        let title = self.reason_title();
        let title = title.as_str();
        let picker_ready =
            self.reason_modal.action != "status:" || !self.reason_modal.target.is_empty();
        // Мятное подтверждение NA-пикера — «В работу» (S7 #2508);
        // доступное имя отличается от кнопки шапки «В работу».
        let primary_text = if delete {
            "Удалить задачу"
        } else if close {
            "Закрыть задачу"
        } else if self.reason_modal.action.starts_with("status:") {
            "В работу"
        } else {
            "Подтвердить"
        };
        let primary_name = if self.reason_modal.action.starts_with("status:") {
            Some("Подтвердить выход")
        } else {
            None
        };
        let attach_busy = self.reason_modal.attach.is_busy();
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::Reason);
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.reason_modal.open,
            448.0,
            |ui, _out| {
                if self.reason_modal.action == "status:" {
                    Self::reason_picker(ui, &mut self.reason_modal.target);
                }
                if delete {
                    let card_title = self.card.as_ref().map(|c| c.title.clone());
                    Self::reason_delete_card(ui, self.reason_modal.number, card_title.as_deref());
                }
                field(
                    ui,
                    if delete {
                        "Причина удаления"
                    } else {
                        // Лейбл эталона пикера (#2531 S4): «ПРИЧИНА»,
                        // не «УКАЖИТЕ ПРИЧИНУ».
                        "Причина"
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
                                hint: "Укажите причину",
                                rows: 4,
                                height: Some(110.0),
                                mono: false,
                                attach_button: false,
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
                        primary_text,
                        primary_name,
                        danger_primary: false,
                        danger_outline: delete || close,
                        show_cancel: true,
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
            "delete" => format!("Удалить задачу #{}", self.reason_modal.number),
            "close" => format!("Закрыть задачу #{}", self.reason_modal.number),
            a if a.starts_with("status:") => "Причина выхода из Требует внимания".to_string(),
            _ => "Вернуть в работу".to_string(),
        }
    }

    /// Пикер стадии (#2409): NA без prev_status — выбор из resume-набора
    /// внутри модалки, а не девяти кнопок в шапке. Ассоциированная
    /// функция с полевым аргументом: тело модалки держит заимствование
    /// `reason_modal.open`, и метод `&mut self` там недоступен.
    fn reason_picker(ui: &mut egui::Ui, target: &mut String) {
        // Компактный dropdown стадии-источника (S7 #2508) вместо
        // списка из девяти радиокнопок. Кастомный попап, а не
        // ComboBox: egui ComboBox в egui_kittest не открывается
        // (прецедент попапа переключателя проектов, #2416).
        field(ui, "Стадия-источник", |ui, lab| {
            let opts: Vec<(&'static str, &'static str)> = crate::card::resume_targets()
                .iter()
                .map(|to| {
                    let name = crate::card::status_name(*to);
                    (name, crate::app_board::status_label(name))
                })
                .collect();
            let selected = opts
                .iter()
                .find(|(v, _)| *v == target.as_str())
                .map(|(_, l)| *l)
                .unwrap_or("Выберите стадию");
            let open_id = egui::Id::unique("reason_picker_open");
            let mut open = ui
                .ctx()
                .data_mut(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
            // Кнопка-кастом (#2531 S4): текст по левому краю, шеврон
            // ⌄ пейтером ВНУТРИ рамки справа (штатный Button текст
            // центрировал, а шеврон стоял снаружи — оба дефекта аудита).
            // Ширина селекта — ширина textarea «Причина» эталона
            // (#2551 S4), не уже на 24px.
            let w = ui.available_width().max(80.0);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), egui::Sense::click());
            let resp = resp.labelled_by(lab);
            {
                let p = ui.painter();
                let bg = if resp.hovered() || open {
                    crate::theme::SURFACE_HIGH
                } else {
                    crate::theme::alpha(crate::theme::FIELD_BG, 242)
                };
                p.rect(
                    rect,
                    egui::CornerRadius::same(theme::RADIUS_TAG),
                    bg,
                    egui::Stroke::new(1.0, crate::theme::BORDER),
                    egui::StrokeKind::Inside,
                );
                p.text(
                    egui::pos2(rect.left() + 12.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    selected,
                    egui::FontId::proportional(theme::TEXT_14),
                    crate::theme::TEXT,
                );
                let stroke = egui::Stroke::new(1.3, crate::theme::TEXT_DIM);
                let cy = rect.center().y;
                p.line_segment(
                    [
                        egui::pos2(rect.right() - 18.0, cy - 2.5),
                        egui::pos2(rect.right() - 12.0, cy + 3.0),
                    ],
                    stroke,
                );
                p.line_segment(
                    [
                        egui::pos2(rect.right() - 12.0, cy + 3.0),
                        egui::pos2(rect.right() - 6.0, cy - 2.5),
                    ],
                    stroke,
                );
            }
            if resp.clicked() {
                open = !open;
                ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
            }
            if open {
                let pos = egui::pos2(resp.rect.left(), resp.rect.bottom() + 4.0);
                let mut chosen: Option<String> = None;
                let popup = egui::Area::new(egui::Id::unique("reason_picker_popup"))
                    .fixed_pos(pos)
                    .order(egui::Order::Foreground)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::new()
                            .fill(crate::theme::SURFACE_HIGH)
                            .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                            .inner_margin(theme::inset_all(theme::SPACE_6))
                            .show(ui, |ui| {
                                ui.set_width(resp.rect.width() - 12.0);
                                ui.vertical(|ui| {
                                    for (value, label) in &opts {
                                        if ui.selectable_label(*target == *value, *label).clicked()
                                        {
                                            chosen = Some(value.to_string());
                                        }
                                    }
                                });
                            })
                            .response
                            .rect
                    });
                if let Some(value) = chosen {
                    *target = value;
                    ui.ctx().data_mut(|d| d.insert_temp(open_id, false));
                } else {
                    let clicked_outside = ui.ctx().input(|i| {
                        i.pointer.any_click()
                            && i.pointer.interact_pos().is_some_and(|pos| {
                                !popup.inner.contains(pos) && !resp.rect.contains(pos)
                            })
                    });
                    if clicked_outside {
                        ui.ctx().data_mut(|d| d.insert_temp(open_id, false));
                    }
                }
            }
        });
    }

    /// Название удаляемой задачи над причиной (E4 #2421): подпись
    /// контекста без рамки поля ввода (#2443) — read-only заголовок
    /// не должен выглядеть как редактируемый инпут.
    fn reason_delete_card(ui: &mut egui::Ui, number: i64, title: Option<&str>) {
        if let Some(title) = title {
            // Лейбла «УДАЛЯЕМАЯ ЗАДАЧА» нет (#2531 S6): плашка на
            // всю ширину модалки (w-full эталона).
            // «#N» и название в рамке read-only (S7 #2508).
            crate::page::card_frame(crate::theme::SURFACE_LOW)
                .inner_margin(theme::inset_all(theme::SPACE_10))
                .show(ui, |ui| {
                    // Одна компактная строка превью эталона
                    // (#2654 S4): «#N» и название в ряд, название
                    // обрезается, а не переносится вторым этажом.
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{number}"))
                                .monospace()
                                .color(crate::theme::TEXT_DIM),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::widgets::soft_breaks(title)).strong(),
                            )
                            .truncate(),
                        );
                    });
                });
            ui.add_space(theme::SPACE_12);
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

/// Радио-карточки режима постановки (S6 #2508): выбранная —
/// мятная точка и рамка, доступные имена прежних чекбоксов
/// сохранены для сценарных шагов модалки.
fn mode_cards(ui: &mut egui::Ui, mode: &mut TaskMode) {
    // Карточки эталона (#2531 S6): одна строка «радио + подпись»,
    // подзаголовков нет (прежние моноширинные подписи раздували
    // карточки и ломали выравнивание). Видимая подпись — эталонная;
    // доступное имя прежнее для сценарных шагов.
    let cards: [(TaskMode, &str, &str, &str); 3] = [
        (
            TaskMode::Normal,
            "Обычная",
            "полный пайплайн",
            "Обычная задача",
        ),
        (
            TaskMode::Direct,
            "Прямая (сразу в работу)",
            "сразу в работу",
            "Прямая задача (сразу в работе)",
        ),
        (
            TaskMode::Draft,
            "Черновик",
            "вне пайплайна до подъёма владельцем",
            "Черновик (вне пайплайна до подъёма владельцем)",
        ),
    ];
    // На узкой модалке карточки стеком: три в ряд шире клампа окна.
    let narrow = ui.available_width() < crate::page::MIN_MODAL_ROW;
    let mut render = |ui: &mut egui::Ui,
                      value: &TaskMode,
                      title: &str,
                      subtitle: &str,
                      accessible: &str,
                      row_h: f32|
     -> f32 {
        let selected = *mode == *value;
        let stroke_c = if selected { theme::MINT } else { theme::BORDER };
        let _ = subtitle;
        ui.set_width(ui.available_width());
        let frame = crate::page::card_frame(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, stroke_c))
            .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_10))
            .show(ui, |ui| {
                // Ширина фрейма — ширина ячейки грида (Low 2 ревью):
                // без set_width фрейм сжимался по контенту и трети
                // выходили разной ширины.
                ui.set_width(ui.available_width());
                // Равная высота ряда эталона: min_height фрейма по
                // общей высоте ряда, замеренной по факту переноса
                // подписей (galley с wrap, см. mode_cards ниже).
                ui.set_min_height((row_h - 20.0).max(0.0));
                // Ряд не тянется глобальной высотой контролов (34):
                // эталонная карточка — одна строка текста.
                ui.style_mut().spacing.interact_size.y = 16.0;
                ui.horizontal(|ui| {
                    // Радио пейтером (#2551 S4): кольцо с внутренней
                    // точкой у выбранного, как у радио эталона.
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                    let ring_c = if selected {
                        theme::MINT
                    } else {
                        theme::TEXT_DIM
                    };
                    ui.painter().circle_stroke(
                        dot_rect.center(),
                        6.0,
                        egui::Stroke::new(1.3, ring_c),
                    );
                    if selected {
                        ui.painter()
                            .circle_filled(dot_rect.center(), 2.6, theme::MINT);
                    }
                    ui.add_space(theme::SPACE_2);
                    // Подпись в одну строку эталона («Прямая (сразу в
                    // работу)» не переносится, #2551 S4): truncate
                    // вместо wrap; клик берёт весь фрейм ниже.
                    ui.add(
                        egui::Label::new(
                            RichText::new(title).size(theme::TEXT_12).color(theme::TEXT),
                        )
                        .truncate(),
                    );
                });
            });
        let frame_resp = frame
            .response
            .interact(egui::Sense::click())
            .accessible_name(accessible);
        if frame_resp.clicked() {
            *mode = *value;
        }
        frame.response.rect.height()
    };
    if narrow {
        for (value, title, subtitle, accessible) in &cards {
            render(ui, value, title, subtitle, accessible, 0.0);
            ui.add_space(theme::SPACE_6);
        }
    } else {
        // Ряд с зазорами эталона (#2531 Low 2): ui.columns(3) без
        // межколоночного интервала слипал рамки в одну плашку.
        // horizontal_top: обычный horizontal центрировал аллокации
        // высоты 0 по высоте ряда — карточки вставали лесенкой
        // (баг тестера раунда 1). Общая высота ряда — по факту
        // переноса подписей: galley с wrap по доступной ширине
        // одна строка с truncate в рендере), детерминированно в любом харнессе.
        ui.horizontal_top(|ui| {
            let cell = (ui.available_width() - 16.0) / 3.0;
            // Высота по ФАКТУ переноса (Common ревью раунда 3): galley
            // подписи с wrap по той же доступной ширине — число строк
            // целочисленным делением ширины не моделируется egui-wrap.
            // Замер — Одна строка, как рендер с truncate (#2551-ревью Low):
            // прежний wrap-замер раздувал ряд под две строки подписи.
            let text_h = |t: &str| {
                ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        t.to_string(),
                        egui::FontId::proportional(theme::TEXT_12),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .y
                })
            };
            let max_text_h = cards.iter().map(|c| text_h(c.1)).fold(0.0f32, f32::max);
            // Поля фрейма (20 = 2×10) + высота строки (радио 16 / текст).
            let row_h = 20.0 + max_text_h.max(16.0);
            for (value, title, subtitle, accessible) in &cards {
                ui.allocate_ui_with_layout(
                    egui::vec2(cell, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| render(ui, value, title, subtitle, accessible, row_h),
                );
                ui.add_space(theme::SPACE_8);
            }
        });
    }
}

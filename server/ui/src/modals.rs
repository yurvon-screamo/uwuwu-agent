//! Модалки (#2370): единым chrome `modal_window`, поля — `labelled_by`.

use super::app::{App, SaveKind};
use crate::fields::{enum_field, field, text_field, EnumFieldCfg, TextFieldCfg};
use crate::theme;
use crate::widgets;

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

    /// Исход модалки крона: удаление записи или сохранение (PATCH/POST).
    pub(crate) fn submit_cron(&mut self, delete_clicked: bool, primary: bool) {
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
        // #2608: окно есть — причина обязательная: подтверждение
        // недоступно при пустой причине для всех действий модалки.
        let reason_ready = !self.reason_modal.reason.trim().is_empty();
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
        // Классы карточки для фильтра пикера (#2608): снимок до модалки.
        let (picker_direct, picker_depth) = self
            .card
            .as_ref()
            .filter(|c| c.number == self.reason_modal.number)
            .map(|c| (c.direct, c.depth.clone()))
            .unwrap_or((false, String::from("full")));
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.reason_modal.open,
            448.0,
            |ui, _out| {
                if self.reason_modal.action == "status:" {
                    Self::reason_picker(
                        ui,
                        &mut self.reason_modal.target,
                        picker_direct,
                        &picker_depth,
                    );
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
                        primary_enabled: picker_ready && reason_ready && !attach_busy,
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
            a if a.starts_with("status:") => {
                // Заголовок по исходному статусу карточки (#2608):
                // UserReview → In Progress — возврат в работу, не NA-выход.
                let from_review = self
                    .card
                    .as_ref()
                    .filter(|c| c.number == self.reason_modal.number)
                    .is_some_and(|c| c.status == "Review");
                if from_review {
                    "Вернуть в работу".to_string()
                } else {
                    "Причина выхода из Требует внимания".to_string()
                }
            }
            _ => "Вернуть в работу".to_string(),
        }
    }

    /// Пикер стадии (#2409): NA без prev_status — выбор из resume-набора
    /// внутри модалки, а не девяти кнопок в шапке. Ассоциированная
    /// функция с полевым аргументом: тело модалки держит заимствование
    /// `reason_modal.open`, и метод `&mut self` там недоступен.
    fn reason_picker(ui: &mut egui::Ui, target: &mut String, direct: bool, depth: &str) {
        // Компактный dropdown стадии-источника (S7 #2508) вместо
        // списка из девяти радиокнопок. Кастомный попап, а не
        // ComboBox: egui ComboBox в egui_kittest не открывается
        // (прецедент попапа переключателя проектов, #2416).
        field(ui, "Стадия-источник", |ui, lab| {
            let opts: Vec<(&'static str, &'static str)> =
                crate::card::resume_targets_for(direct, depth)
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

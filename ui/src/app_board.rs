//! Доска и карточка задачи (#1531 С7): рендер колонок и карточки.

use super::app::{
    actor_label, group_of, itog_section, stage_label, App, ReasonModal, GROUPS, STATUSES,
};
use crate::api::TaskRow;
use crate::theme;
use egui::{RichText, ScrollArea};

impl App {
    pub(crate) fn board_view(&mut self, ui: &mut egui::Ui) {
        if self.card.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| {
                    if ui.button("← К доске").clicked() {
                        self.card = None;
                    }
                    if self.card.is_some() {
                        self.card_view(ui);
                    }
                });
            return;
        }
        let mut open_number: Option<i64> = None;
        let columns_data: Vec<Vec<TaskRow>> = GROUPS
            .iter()
            .enumerate()
            .map(|(gi, _)| {
                self.board
                    .iter()
                    .filter(|t| group_of(&t.status) == gi)
                    .cloned()
                    .collect()
            })
            .collect();
        let collapsed = self.collapsed_work;
        let mut clicked: Option<i64> = None;
        let mut toggle_collapse = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                // Поиск по номеру: открывает и удалённую карточку (восстановление).
                ui.horizontal(|ui| {
                    ui.label("Номер задачи:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search_number)
                            .hint_text("номер задачи"),
                    );
                    if ui.button("Открыть").clicked() {
                        if let Ok(n) = self.search_number.trim().parse::<i64>() {
                            open_number = Some(n);
                        }
                    }
                });
                ui.columns(6, |cols| {
                    for (gi, (name, _statuses)) in GROUPS.iter().enumerate() {
                        let col = &mut cols[gi];
                        let rows = &columns_data[gi];
                        let danger = *name == "Требуется внимания";
                        col.label(
                            RichText::new(format!("{name} · {}", rows.len()))
                                .strong()
                                .color(if danger { theme::ERROR } else { theme::TEXT }),
                        );
                        if *name == "В работе"
                            && col
                                .button(if collapsed {
                                    "Развернуть"
                                } else {
                                    "Свернуть"
                                })
                                .clicked()
                        {
                            toggle_collapse = true;
                        }
                        col.separator();
                        if collapsed && *name == "В работе" {
                            continue;
                        }
                        ScrollArea::vertical()
                            .id_salt(format!("board-col-{gi}"))
                            .show(col, |ui| {
                                for t in rows {
                                    let resp = egui::Frame::new()
                                        .fill(theme::SURFACE)
                                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "#{}  {}",
                                                    t.number, t.title
                                                ))
                                                .strong(),
                                            );
                                            if let Some(stage) = &t.stage_slot {
                                                ui.label(
                                                    RichText::new(stage_label(stage))
                                                        .color(theme::MINT)
                                                        .small(),
                                                );
                                            }
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {} · {}",
                                                    t.status,
                                                    t.kind.as_deref().unwrap_or("—"),
                                                    if t.priority.is_empty() {
                                                        "—".into()
                                                    } else {
                                                        t.priority.clone()
                                                    }
                                                ))
                                                .color(theme::TEXT_DIM)
                                                .small(),
                                            );
                                        })
                                        .response;
                                    if resp.clicked() {
                                        clicked = Some(t.number);
                                    }
                                }
                            });
                    }
                });
            });
        if toggle_collapse {
            self.collapsed_work = !self.collapsed_work;
        }
        if let Some(n) = clicked {
            self.api.spawn_card(self.tx(), n);
        }
    }

    pub(crate) fn card_view(&mut self, ui: &mut egui::Ui) {
        let Some(card) = self.card.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("#{}", card.number))
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
            if ui.button("Вернуть в работу").clicked() {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "reopen".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if ui
                .button(RichText::new("Закрыть").color(theme::ERROR))
                .clicked()
            {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "close".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if ui.button("Удалить").clicked() {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "delete".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if card.status == "Deleted" && ui.button("Восстановить").clicked() {
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    format!("/api/tasks/{}/restore", card.number),
                    serde_json::json!({}),
                );
            }
        });
        ui.label(RichText::new(&card.title).size(22.0).strong());
        ui.separator();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Итог").strong().color(theme::MINT));
                ScrollArea::vertical()
                    .id_salt("card-itog")
                    .max_height(180.0)
                    .show(ui, |ui| match itog_section(&card.body) {
                        Some(itog) => {
                            egui_commonmark::CommonMarkViewer::new().show(
                                ui,
                                &mut self.commonmark,
                                &itog,
                            );
                        }
                        None => {
                            ui.label(
                                RichText::new("Секции «Итог» в теле нет.").color(theme::TEXT_DIM),
                            );
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("Параметры").strong().color(theme::MINT));
                egui::Grid::new("params").num_columns(2).show(ui, |ui| {
                    ui.label("Статус");
                    let mut st = card.status.clone();
                    egui::ComboBox::from_id_salt("status_combo")
                        .selected_text(st.clone())
                        .show_ui(ui, |ui| {
                            for s in STATUSES {
                                ui.selectable_value(&mut st, s.to_string(), s);
                            }
                        });
                    if st != card.status {
                        let over = card.status == "Done" || card.status == "Deleted";
                        let body = if over {
                            serde_json::json!({ "status": st, "override_status": true })
                        } else {
                            serde_json::json!({ "status": st })
                        };
                        self.api.spawn_send(
                            self.tx(),
                            "PATCH".into(),
                            format!("/api/tasks/{}", card.number),
                            body,
                        );
                        // без оптимизма: карточку обновит ответ сервера (poll)
                    }
                    ui.end_row();
                    ui.label("Тип");
                    ui.label(card.kind.clone().unwrap_or_else(|| "—".into()));
                    ui.end_row();
                    ui.label("Приоритет");
                    ui.label(if card.priority.is_empty() {
                        "—".into()
                    } else {
                        card.priority.clone()
                    });
                    ui.end_row();
                    ui.label("Сложность");
                    ui.label(&card.complexity);
                    ui.end_row();
                    ui.label("Глубина");
                    ui.label(&card.depth);
                    ui.end_row();
                    ui.label("Direct");
                    ui.label(if card.direct { "да" } else { "нет" });
                    ui.end_row();
                    ui.label("Автомерж");
                    ui.label(if card.automerge { "вкл" } else { "выкл" });
                    ui.end_row();
                    ui.label("Ветка");
                    ui.label(card.branch.clone().unwrap_or_else(|| "—".into()));
                    ui.end_row();
                    ui.label("PR");
                    match &card.pr {
                        Some(pr) => {
                            ui.hyperlink(pr.clone());
                        }
                        None => {
                            ui.label("—");
                        }
                    }
                    ui.end_row();
                });
            });
        });
        ui.separator();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui_commonmark::CommonMarkViewer::new().show(
                    ui,
                    &mut self.commonmark,
                    &card.body.clone(),
                );
                ui.separator();
                ui.label(RichText::new("Комментарии").strong().color(theme::MINT));
                ui.horizontal(|ui| {
                    let mut kinds: Vec<String> =
                        card.comments.iter().map(|c| c.actor_kind.clone()).collect();
                    kinds.sort();
                    kinds.dedup();
                    for f in std::iter::once("Все".to_string()).chain(kinds.iter().cloned()) {
                        if ui
                            .selectable_label(self.comment_filter == f, actor_label(&f))
                            .clicked()
                        {
                            self.comment_filter = f.clone();
                        }
                    }
                });
                for c in &card.comments {
                    if self.comment_filter != "Все" && c.actor_kind != self.comment_filter {
                        continue;
                    }
                    ui.label(
                        RichText::new(format!("{} · {}", actor_label(&c.actor_kind), c.created_ms))
                            .color(theme::TEXT_DIM)
                            .small(),
                    );
                    egui_commonmark::CommonMarkViewer::new().show(
                        ui,
                        &mut self.commonmark,
                        &c.body,
                    );
                    if ui.small_button("Ответить").clicked() {
                        self.reply_to = Some(c.id);
                    }
                    ui.separator();
                }
                if let Some(rid) = self.reply_to {
                    ui.label(
                        RichText::new(format!("Ответ на комментарий #{rid}"))
                            .color(theme::TEXT_DIM),
                    );
                }
                ui.text_edit_multiline(&mut self.comment_text);
                if ui.button("Отправить").clicked() && !self.comment_text.trim().is_empty()
                {
                    let text = self.comment_text.clone();
                    let mut payload = serde_json::json!({ "text": text });
                    if let Some(rid) = self.reply_to {
                        payload["reply_to"] = serde_json::json!(rid.to_string());
                    }
                    self.api.spawn_send(
                        self.tx(),
                        "POST".into(),
                        format!("/api/tasks/{}/comments", card.number),
                        payload,
                    );
                    self.awaiting_comment = true;
                }
            });
    }
}

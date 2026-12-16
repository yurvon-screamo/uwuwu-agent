//! Модалка расписания (#2654 S9: вынесено из modals.rs под
//! размерный канон и сложность).

use super::app::{App, ComboCfg};
use crate::fields::{field, text_combo, text_field, TextFieldCfg};
use crate::theme;
use crate::widgets;

impl App {
    pub(crate) fn cron_modal(&mut self, ctx: &egui::Context) {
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
                let head_job = widgets::accordion_title_job("ПАРАМЕТРЫ", &summary);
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
}

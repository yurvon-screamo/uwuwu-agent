//! Модалки секретов (#2507): создание/правка одной формой и
//! подтверждение удаления. Живут вне `modals.rs` (там механический
//! счётчик `modal_window` равен четырём).

use super::app::{App, SaveKind};
use crate::fields::{field, text_field, TextFieldCfg};
use crate::theme;
use crate::widgets;
use egui::RichText;

impl App {
    /// Модалка создания/редактирования секрета (#2507): сохранение —
    /// `save_pending`, ошибка — внутри окна, по образцу устройства.
    pub(crate) fn secret_modal(&mut self, ctx: &egui::Context) {
        if !self.secret_modal.open {
            return;
        }
        let editing = self.secret_modal.editing;
        let title = if editing {
            "Изменить секрет"
        } else {
            "Новый секрет"
        };
        let replace = self.secret_modal.replace_value;
        let can = !self.secret_modal.name.trim().is_empty()
            && ((!editing && !self.secret_modal.value.is_empty())
                || (editing && (!replace || !self.secret_modal.value.is_empty())))
            && self.save_pending.is_none();
        let error = self.secret_modal.error.clone();
        let value_hint = if editing {
            "Новое значение"
        } else {
            "Значение секрета"
        };
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.secret_modal.open,
            512.0,
            |ui, _out| {
                text_field(
                    ui,
                    TextFieldCfg {
                        label: "Название",
                        mono: true,
                        enabled: !editing,
                        hint: "api_token",
                    },
                    &mut self.secret_modal.name,
                );
                if editing {
                    // #2595: имя неизменяемо — подпись вместо молчаливого
                    // disabled-поля, которое выглядит редактируемым.
                    ui.label(
                        RichText::new(
                            "Название неизменяемо: переименование — новый секрет, этот удалить.",
                        )
                        .size(theme::TEXT_12)
                        .color(theme::TEXT_DIM),
                    );
                    ui.add_space(theme::SPACE_4);
                }
                text_field(
                    ui,
                    TextFieldCfg {
                        label: "Описание",
                        mono: false,
                        enabled: true,
                        hint: "Для чего нужен секрет",
                    },
                    &mut self.secret_modal.description,
                );
                // #2595: замена значения при правке — только явным
                // тогглом с предупреждением (стандартный паттерн
                // хранилищ секретов); молчаливый ввод в поле поверх
                // старого значения — главный сценарий потери.
                if editing {
                    ui.checkbox(&mut self.secret_modal.replace_value, "Заменить значение");
                    if !self.secret_modal.replace_value {
                        self.secret_modal.value.clear();
                        ui.label(
                            RichText::new(
                                "Значение не отображается и не изменится — правьте только описание.",
                            )
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                "Текущее значение не показывается. Сохранение перезапишет его новым — старое вернуть нельзя.",
                            )
                            .size(theme::TEXT_12)
                            .color(theme::ERROR),
                        );
                    }
                    ui.add_space(theme::SPACE_6);
                }
                let show = &mut self.secret_modal.show_value;
                if !editing || replace {
                    field(ui, "Значение", |ui, lab| {
                        // Глаз внутри рамки поля у правого края эталона
                        // (#2551-ревью Common): единая рамка поля, глаз
                        // внутри неё — как поле пароля экрана входа.
                        egui::Frame::new()
                            .fill(theme::FIELD_BG)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                            .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_5))
                            .show(ui, |ui| {
                                // Высота ряда — по глазу (22), рамку дают
                                // поля: плейсхолдер по центру, не вверху
                                // поля высотой 1.5× остальных (#2654 S8).
                                ui.style_mut().spacing.interact_size.y = 22.0;
                                let w = ui.available_width();
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.secret_modal.value)
                                            .frame(egui::Frame::NONE)
                                            .password(!*show)
                                            .hint_text(
                                                egui::RichText::new(value_hint.to_string())
                                                    .color(theme::TEXT_DIM),
                                            )
                                            .desired_width((w - 34.0).max(60.0)),
                                    )
                                    .labelled_by(lab);
                                    if crate::icons::eye_button_named(
                                        ui,
                                        *show,
                                        "Показать значение",
                                    ) {
                                        *show = !*show;
                                    }
                                });
                            });
                    });
                }
                if let Some(err) = &error {
                    ui.label(RichText::new(err).color(theme::ERROR));
                    ui.add_space(theme::SPACE_8);
                }
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Сохранить",
                        primary_name: None,
                        primary_enabled: can,
                        danger_primary: false,
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can {
            self.save_pending = Some(SaveKind::Secret);
            let mut body = serde_json::json!({
                "description": self.secret_modal.description,
            });
            if !editing || self.secret_modal.replace_value {
                body["value"] = serde_json::json!(self.secret_modal.value);
            }
            let path =
                crate::api::secrets_key_path(&self.project.clone(), self.secret_modal.name.trim());
            self.api.spawn_send(self.tx(), "PUT".into(), path, body);
        }
    }

    /// Подтверждение удаления секрета (#2507): текст предупреждения
    /// макета дословно со слотом имени; без подтверждения запроса нет.
    pub(crate) fn secret_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(key) = self.secret_delete.clone() else {
            return;
        };
        let error = self.secret_delete_error.clone();
        let confirm_enabled = self.save_pending.is_none();
        let mut is_open = true;
        let outcome = widgets::modal_window(
            ctx,
            "Удалить секрет?",
            &mut is_open,
            448.0,
            |ui, _out| {
                // Красного треугольника предупреждения в эталоне
                // удаления секрета нет (#2654 S8) — только текст.
                // Текст приглушённый, белое — только имя (#2551 S6).
                {
                    let mut job = egui::text::LayoutJob::default();
                    let mut push = |text: &str, fg: egui::Color32, mono: bool| {
                        use egui::text::{ByteIndex, LayoutSection};
                        let start = job.text.len();
                        job.text.push_str(text);
                        job.sections.push(LayoutSection {
                            leading_space: 0.0,
                            byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
                            format: egui::TextFormat {
                                font_id: if mono {
                                    egui::FontId::monospace(theme::TEXT_14)
                                } else {
                                    egui::FontId::proportional(theme::TEXT_14)
                                },
                                color: fg,
                                ..Default::default()
                            },
                        });
                    };
                    push("Секрет ", theme::TEXT_DIM, false);
                    push(&key, theme::TEXT, true);
                    push(
                        " будет удалён из проекта. Задачи, использующие эту переменную, потеряют к ней доступ",
                        theme::TEXT_DIM,
                        false,
                    );
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                }
                if let Some(err) = &error {
                    ui.add_space(theme::SPACE_8);
                    ui.label(RichText::new(err).color(theme::ERROR));
                }
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Удалить",
                        primary_name: Some("Подтвердить удаление секрета"),
                        primary_enabled: confirm_enabled,
                        danger_primary: false,
                        danger_outline: true,
                        show_cancel: true,
                    },
                    |_ui| {},
                );
            },
        );
        if outcome.primary && confirm_enabled {
            self.save_pending = Some(SaveKind::SecretDelete);
            let path = crate::api::secrets_key_path(&self.project.clone(), &key);
            self.api
                .spawn_send(self.tx(), "DELETE".into(), path, serde_json::json!({}));
        } else if outcome.cancel || !is_open {
            self.secret_delete = None;
            self.secret_delete_error = None;
        }
    }
}

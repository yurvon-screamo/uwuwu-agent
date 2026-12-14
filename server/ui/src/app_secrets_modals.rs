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
        let can = !self.secret_modal.name.trim().is_empty()
            && (editing || !self.secret_modal.value.is_empty())
            && self.save_pending.is_none();
        let error = self.secret_modal.error.clone();
        let value_hint = if editing {
            "Пусто — значение не изменится"
        } else {
            "Значение секрета"
        };
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.secret_modal.open,
            560.0,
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
                let show = &mut self.secret_modal.show_value;
                field(ui, "Значение", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.secret_modal.value)
                            .password(!*show)
                            .hint_text(
                                egui::RichText::new(value_hint.to_string()).color(theme::TEXT_DIM),
                            )
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                    ui.add_space(4.0);
                    ui.checkbox(show, "Показать значение");
                });
                if let Some(err) = &error {
                    ui.label(RichText::new(err).color(theme::ERROR));
                    ui.add_space(8.0);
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
            if !editing || !self.secret_modal.value.is_empty() {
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
            440.0,
            |ui, _out| {
                ui.vertical_centered(|ui| {
                    crate::icons::warning_icon(ui, 36.0);
                });
                ui.add_space(10.0);
                widgets::wrap_label(
                    ui,
                    RichText::new(format!(
                        "Секрет {key} будет удалён из проекта. \
                         Задачи, использующие эту переменную, потеряют к ней доступ"
                    ))
                    .color(theme::TEXT),
                );
                if let Some(err) = &error {
                    ui.add_space(8.0);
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
                        danger_primary: true,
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

//! Экран устройств контура (#2415): глобальный список по макетам
//! Stitch — счётчик, строки с пилюлей статуса и относительным
//! временем, честное пустое состояние. Состояния чтения —
//! `DevicesLoad` по образцу экрана проектов (#2416).

use super::app::{App, DeviceDisconnect, DeviceModal, DevicesLoad};
use crate::api::DeviceRow;
use crate::app_views::content_width;
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

/// Относительное «виделось» устройства (#2415): пороги — контракт
/// плана (10 сек / 60 сек / 60 мин / 24 часа), формы часов и дней —
/// через `widgets::plural` (час/часа/часов, день/дня/дней);
/// отрицательный возраст (расхождение часов) — «только что».
pub(crate) fn relative_seen(last_seen_ms: i64, now_ms: i64) -> String {
    let age_secs = ((now_ms - last_seen_ms) / 1000).max(0);
    if age_secs < 10 {
        "только что".into()
    } else if age_secs < 60 {
        format!("{age_secs} сек назад")
    } else if age_secs < 3_600 {
        format!(
            "{} назад",
            widgets::plural((age_secs / 60) as usize, "мин", "мин", "мин")
        )
    } else if age_secs < 86_400 {
        format!(
            "{} назад",
            widgets::plural((age_secs / 3_600) as usize, "час", "часа", "часов")
        )
    } else {
        format!(
            "{} назад",
            widgets::plural((age_secs / 86_400) as usize, "день", "дня", "дней")
        )
    }
}

impl App {
    /// Глобальный экран устройств (#2415): шапка — в `app_screens`
    /// (`projects_top_bar` с активным пунктом «Устройства»).
    pub(crate) fn devices_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                ScrollArea::vertical()
                    .id_salt("devices_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let w = content_width(ui.available_width());
                        let side = ((ui.available_width() - w) / 2.0).max(0.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(w);
                                self.devices_body(ui);
                            });
                        });
                    });
            });
    }

    fn devices_body(&mut self, ui: &mut egui::Ui) {
        ui.add_space(20.0);
        widgets::eyebrow(ui, "⌘", "NODES // УСТРОЙСТВА КОНТУРА");
        ui.add_space(6.0);
        match &self.devices_load {
            DevicesLoad::Loading => {
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            DevicesLoad::Failed(e) => {
                let err = crate::api::devices_error_text(e);
                ui.label(RichText::new(err).color(theme::ERROR));
                ui.add_space(10.0);
                if widgets::ghost_button(ui, "Повторить") {
                    self.devices_load = DevicesLoad::Loading;
                    self.refresh_devices();
                }
            }
            DevicesLoad::Loaded => {
                let n = self.devices.len();
                let count = widgets::plural(n, "устройство", "устройства", "устройств");
                let mut connect = false;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("⟐ Устройства")
                            .size(26.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    widgets::count_chip(ui, &count, theme::SKY);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        connect = widgets::primary_button_named(
                            ui,
                            "Подключить",
                            "Подключить устройство",
                        );
                    });
                });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(12.0);
                if n == 0 {
                    self.devices_empty(ui);
                } else {
                    self.devices_list(ui);
                }
                if connect {
                    self.open_new_device();
                }
            }
        }
    }

    fn open_new_device(&mut self) {
        self.device_modal = DeviceModal {
            open: true,
            id: None,
            name: String::new(),
            spec: String::new(),
            error: None,
        };
    }

    /// Пустое состояние макета (#2415): только при Loaded и пустом
    /// списке — сбой чтения сюда не попадает (DevicesLoad::Failed).
    fn devices_empty(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            crate::icons::device_icon(ui, 44.0);
            ui.add_space(12.0);
            ui.label(
                RichText::new("Нет подключённых устройств")
                    .size(18.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Подключите локальную машину или удалённый сервер, \
                     чтобы отслеживать их статус в контуре.",
                )
                .color(theme::TEXT_DIM),
            );
            ui.add_space(16.0);
            if widgets::primary_button_named(ui, "Подключить устройство", "Подключить устройство")
            {
                self.open_new_device();
            }
        });
    }

    fn devices_list(&mut self, ui: &mut egui::Ui) {
        let now = self.devices_now();
        let mut edit: Option<DeviceRow> = None;
        let mut disconnect: Option<DeviceRow> = None;
        for d in self.devices.clone() {
            match self.device_row(ui, &d, now) {
                DeviceAction::Edit => edit = Some(d.clone()),
                DeviceAction::Disconnect => disconnect = Some(d.clone()),
                DeviceAction::None => {}
            }
        }
        if let Some(d) = edit {
            self.device_modal = DeviceModal {
                open: true,
                id: Some(d.id),
                name: d.name,
                spec: d.spec,
                error: None,
            };
        }
        if let Some(d) = disconnect {
            self.device_disconnect = DeviceDisconnect {
                open: true,
                id: d.id,
                name: d.name,
                error: None,
            };
        }
    }

    fn device_row(&self, ui: &mut egui::Ui, d: &DeviceRow, now_ms: i64) -> DeviceAction {
        let mut action = DeviceAction::None;
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    crate::icons::device_icon(ui, 24.0);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            widgets::wrap_label(
                                ui,
                                RichText::new(widgets::soft_breaks(&d.name))
                                    .size(17.0)
                                    .strong()
                                    .color(theme::TEXT),
                            );
                            let (label, pill) = if d.online {
                                ("онлайн", theme::pill(theme::MINT))
                            } else {
                                ("не в сети", theme::pill_dim())
                            };
                            widgets::pill(ui, label, &pill);
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            widgets::wrap_label(
                                ui,
                                RichText::new(widgets::soft_breaks(&d.spec)).color(theme::TEXT_DIM),
                            );
                            ui.label(RichText::new("·").color(theme::TEXT_DIM));
                            ui.label(
                                RichText::new(relative_seen(d.last_seen_ms, now_ms))
                                    .color(theme::TEXT_DIM),
                            );
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::icons::icon_button(
                            ui,
                            true,
                            &format!("Отключить устройство: {}", d.name),
                        ) {
                            action = DeviceAction::Disconnect;
                        }
                        if crate::icons::icon_button(
                            ui,
                            false,
                            &format!("Редактировать устройство: {}", d.name),
                        ) {
                            action = DeviceAction::Edit;
                        }
                    });
                });
            });
        ui.add_space(10.0);
        action
    }
}

enum DeviceAction {
    None,
    Edit,
    Disconnect,
}

#[cfg(test)]
mod tests {
    use super::relative_seen;

    #[test]
    fn relative_seen_thresholds_and_plurals() {
        let now = 1_800_000_000_000;
        let ago = |secs: i64| relative_seen(now - secs * 1000, now);
        assert_eq!(ago(0), "только что");
        assert_eq!(ago(9), "только что");
        assert_eq!(ago(10), "10 сек назад");
        assert_eq!(ago(59), "59 сек назад");
        assert_eq!(ago(60), "1 мин назад");
        assert_eq!(ago(3_599), "59 мин назад");
        assert_eq!(ago(3_600), "1 час назад");
        assert_eq!(ago(2 * 3_600), "2 часа назад");
        assert_eq!(ago(5 * 3_600), "5 часов назад");
        assert_eq!(ago(23 * 3_600), "23 часа назад");
        assert_eq!(ago(86_400), "1 день назад");
        assert_eq!(ago(2 * 86_400), "2 дня назад");
        assert_eq!(ago(5 * 86_400), "5 дней назад");
        assert_eq!(relative_seen(now + 60_000, now), "только что");
    }
}

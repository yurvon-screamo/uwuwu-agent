//! Вкладка «Подключения» (#2375): список OAuth-подключений
//! рабочего места по образцу расписания (`schedule_view`),
//! отдельный модуль рядом с `app_views` — файл `app.rs` за
//! порогом дробления, новые ветки туда не наращиваем.

use super::app::{App, ConnectionModal, ConnectionsLoad};
use crate::api::ConnectionRow;
use crate::app_views::page_scroll;
use crate::theme;
use crate::widgets;
use egui::RichText;

fn scopes_text(c: &ConnectionRow) -> String {
    let scopes = if c.allowed_scopes.is_empty() {
        &c.default_scopes
    } else {
        &c.allowed_scopes
    };
    scopes.join(" ")
}

fn display_name(c: &ConnectionRow) -> String {
    if c.name.trim().is_empty() {
        c.client_id.clone()
    } else {
        c.name.clone()
    }
}

impl App {
    /// Сообщения контура подключений (#2375) одним местом — ради
    /// порога сложности `poll` в app.rs. None — не наше сообщение.
    pub(crate) fn take_connection_msg(&mut self, msg: crate::api::Msg) -> Option<crate::api::Msg> {
        use super::app::Screen;
        use crate::api::Msg;
        match msg {
            Msg::Connections(rows) => {
                self.connections = rows;
                self.connections_load = ConnectionsLoad::Loaded;
                self.connections_in_flight = false;
                self.poll_in_flight = false;
                None
            }
            Msg::ConnectionsFailed(e) => {
                self.connections_in_flight = false;
                self.poll_in_flight = false;
                if e.starts_with("HTTP 401") && self.screen != Screen::Login {
                    self.enter_login_on_401();
                } else {
                    self.connections_load =
                        ConnectionsLoad::Failed(crate::api::connection_error_text(&e));
                }
                None
            }
            Msg::Registered {
                client_id,
                client_secret,
            } => {
                self.registered_secret = Some((client_id, client_secret));
                self.save_pending = None;
                self.connection_error = None;
                self.refresh_connections();
                None
            }
            other => Some(other),
        }
    }

    pub(crate) fn connections_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "connections-page-scroll", |ui| {
                    self.connections_header(ui);
                    self.connections_body(ui);
                });
            });
    }

    fn connections_header(&mut self, ui: &mut egui::Ui) {
        widgets::eyebrow(ui, "◈", "OAUTH  //  ПОДКЛЮЧЕНИЯ");
        ui.add_space(6.0);
        let mut clicked = false;
        let count_text = widgets::plural(
            self.connections.len(),
            "подключение",
            "подключения",
            "подключений",
        );
        // Узкий экран: кнопка своей строкой — впритык к правому краю
        // на ширине 540 снимок расходится между адаптерами по краю.
        if ui.available_width() < 620.0 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Подключения").size(26.0).strong());
                widgets::count_chip(ui, &count_text, theme::SKY);
            });
            ui.add_space(8.0);
            clicked = widgets::primary_button_named(ui, "+  Новое подключение", "＋ Подключение");
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Подключения").size(26.0).strong());
                widgets::count_chip(ui, &count_text, theme::SKY);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clicked =
                        widgets::primary_button_named(ui, "+  Новое подключение", "＋ Подключение");
                });
            });
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(4.0);
        if clicked {
            self.connection_modal = ConnectionModal {
                open: true,
                name: String::new(),
                redirect_uris: String::new(),
                scopes: String::new(),
            };
            self.registered_secret = None;
            self.connection_error = None;
        }
    }

    fn connections_body(&mut self, ui: &mut egui::Ui) {
        match &self.connections_load {
            ConnectionsLoad::Loading => {
                ui.add_space(48.0);
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            ConnectionsLoad::Failed(e) => {
                ui.add_space(48.0);
                ui.label(RichText::new(e.clone()).color(theme::ERROR));
                ui.add_space(10.0);
                if widgets::ghost_button(ui, "Повторить") {
                    self.load_connections();
                }
            }
            ConnectionsLoad::Loaded => {
                if self.connections.is_empty() {
                    ui.add_space(48.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("◈").monospace().size(32.0).color(theme::MINT));
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("Нет подключений")
                                .size(18.0)
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Зарегистрируйте первое кнопкой выше.")
                                .color(theme::TEXT_DIM),
                        );
                    });
                } else {
                    self.connections_list(ui);
                }
            }
        }
    }

    fn connections_list(&mut self, ui: &mut egui::Ui) {
        let rows = self.connections.clone();
        let mut delete: Option<(String, String)> = None;
        // Скролл страницы уже держит page_scroll; строки идут подряд.
        for c in &rows {
            if self.connection_row(ui, c) {
                delete = Some((c.client_id.clone(), display_name(c)));
            }
        }
        if let Some(pair) = delete {
            self.delete_confirm = Some(pair);
            self.connection_error = None;
        }
    }

    /// Строка подключения; true — нажата корзина (подтверждение
    /// удаления открывает список после прохода по строкам).
    fn connection_row(&mut self, ui: &mut egui::Ui, c: &ConnectionRow) -> bool {
        let mut del_clicked = false;
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◈").monospace().color(theme::MINT));
                    let name = display_name(c);
                    widgets::wrap_label(ui, RichText::new(widgets::soft_breaks(&name)).strong());
                    let (label, pill) = if c.authorized {
                        ("Подключено", theme::pill(theme::SUCCESS))
                    } else {
                        ("Не подключено", theme::pill_dim())
                    };
                    widgets::pill(ui, label, &pill);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::icons::icon_button(
                            ui,
                            true,
                            &format!("Удалить подключение: {name}"),
                        ) {
                            del_clicked = true;
                        }
                    });
                });
                ui.add_space(8.0);
                for uri in &c.redirect_uris {
                    widgets::wrap_label(
                        ui,
                        RichText::new(widgets::soft_breaks(uri))
                            .monospace()
                            .size(12.0)
                            .color(theme::MINT),
                    );
                }
                let scopes = scopes_text(c);
                if !scopes.is_empty() {
                    ui.add_space(4.0);
                    widgets::wrap_label(
                        ui,
                        RichText::new(widgets::soft_breaks(&scopes)).color(theme::TEXT_DIM),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Обновлено:").color(theme::TEXT_DIM));
                    ui.label(
                        RichText::new(widgets::fmt_dt(c.updated_ms as i64))
                            .monospace()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new(c.client_id.clone())
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                    );
                });
            });
        ui.add_space(10.0);
        del_clicked
    }
}

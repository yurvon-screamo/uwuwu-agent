//! Экран «OAuth клиенты» (#2375, глобальный с #2476; переименован
//! из «Подключения» в S11 #2508): список OAuth-клиентов сервера
//! по образцу расписания (`schedule_view`),
//! отдельный модуль рядом с `app_views` — файл `app.rs` за
//! порогом дробления, новые ветки туда не наращиваем.

use super::app::{App, ConnectionModal, ConnectionsLoad, SaveKind};
use crate::api::ConnectionRow;
use crate::app_views::page_scroll;
use crate::fields::{field, text_field, TextFieldCfg};
use crate::theme;
use crate::widgets;
use egui::RichText;

/// Карточка значения экрана секрета (S11 #2508): подпись, значение
/// в рамке и кнопка копирования в буфер обмена.
fn secret_field(ui: &mut egui::Ui, label: &str, value: &str) {
    widgets::field_label(ui, label);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
        .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                widgets::wrap_label(
                    ui,
                    egui::RichText::new(widgets::soft_breaks(value)).monospace(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::text_button_named(
                        ui,
                        egui::RichText::new("Копировать").color(crate::theme::MINT),
                        &format!("Копировать {label}"),
                    ) {
                        ui.ctx().copy_text(value.to_string());
                    }
                });
            });
        });
}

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
                self.poll_in_flight = false;
                None
            }
            Msg::ConnectionsFailed(e) => {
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
                self.connection_modal.secret_ack = false;
                // Экран секрета всегда открывается (#2375 ревью):
                // владелец мог закрыть форму во время полёта POST —
                // единственный показ секрета при этом не теряется.
                self.connection_modal.open = true;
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
        // Заголовок экрана — «OAuth клиенты» (S11 #2508, переименование
        // раздела «Подключения»): счётчик plain-текстом, без eyebrow.
        let mut clicked = false;
        let count_text = widgets::plural(
            self.connections.len(),
            "клиент",
            "клиента",
            "клиентов",
        );
        // Узкий экран: кнопка своей строкой — впритык к правому краю
        // на ширине 540 снимок расходится между адаптерами по краю.
        if ui.available_width() < 620.0 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("OAuth клиенты").size(26.0).strong());
                ui.label(RichText::new(&count_text).color(theme::TEXT_DIM));
            });
            ui.add_space(8.0);
            clicked = widgets::primary_button_named(ui, "+  Новый клиент", "＋ OAuth клиент");
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("OAuth клиенты").size(26.0).strong());
                ui.label(RichText::new(&count_text).color(theme::TEXT_DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clicked =
                        widgets::primary_button_named(ui, "+  Новый клиент", "＋ OAuth клиент");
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
                secret_ack: false,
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
                    ui.add_space(24.0);
                    widgets::empty_state(
                        ui,
                        "◈",
                        "Нет OAuth клиентов",
                        "Зарегистрируйте первого кнопкой выше.",
                    );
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
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    crate::icons::key_icon(ui, 20.0);
                    let name = display_name(c);
                    widgets::wrap_label(ui, RichText::new(widgets::soft_breaks(&name)).strong());
                    // Статус plain-текстом с точкой (S11 #2508): паузы
                    // у домена нет (К3) — только факт авторизации.
                    let (label, color) = if c.authorized {
                        ("активен", theme::MINT)
                    } else {
                        ("отключён", theme::TEXT_DIM)
                    };
                    ui.label(RichText::new("•").color(color));
                    ui.label(RichText::new(label).color(color));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::icons::icon_button(
                            ui,
                            true,
                            &format!("Удалить OAuth клиент: {name}"),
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
                });
                ui.add_space(4.0);
                // Видимый client_id с копированием в буфер обмена (S11 #2508).
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(c.client_id.clone())
                            .monospace()
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                    );
                    if crate::widgets::text_button_named(
                        ui,
                        RichText::new("Копировать").color(theme::MINT),
                        &format!("Копировать client_id: {}", c.client_id),
                    ) {
                        ui.ctx().copy_text(c.client_id.clone());
                    }
                });
            });
        ui.add_space(10.0);
        del_clicked
    }
    pub(crate) fn connection_register_modal(&mut self, ctx: &egui::Context) {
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
            "Новый OAuth клиент",
            &mut self.connection_modal.open,
            560.0,
            |ui, _out| {
                if let Some(err) = &self.connection_error {
                    ui.label(egui::RichText::new(err.clone()).color(crate::theme::ERROR));
                    ui.add_space(12.0);
                }
                text_field(
                    ui,
                    TextFieldCfg {
                        label: "Название агента",
                        mono: false,
                        enabled: true,
                        hint: "Название агента",
                    },
                    &mut self.connection_modal.name,
                );
                // Доступ — read-only: единственный скоуп tool:write
                // уходит в payload фиксированно (S11 #2508).
                field(ui, "Доступ", |ui, lab| {
                    egui::Frame::new()
                        .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                        .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("tool:write")
                                        .monospace()
                                        .color(crate::theme::MINT),
                                )
                                .labelled_by(lab);
                                ui.label(
                                    egui::RichText::new("Единственный доступ")
                                        .color(crate::theme::TEXT_DIM),
                                );
                            });
                        });
                });
                field(
                    ui,
                    "Адреса переадресации (по одному в строке)",
                    |ui, lab| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.connection_modal.redirect_uris)
                                .font(egui::FontId::monospace(13.0))
                                .hint_text("https://example.com/callback")
                                .desired_width(f32::INFINITY)
                                .desired_rows(2),
                        )
                        .labelled_by(lab);
                    },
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
                        danger_primary: false, show_cancel: true,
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
            // Единственный доступ эталона: фиксированный скоуп.
            payload["scopes"] = serde_json::json!("tool:write");
            self.api.spawn_register_connection(self.tx(), payload);
        }
        if !self.connection_modal.open {
            self.connection_error = None;
        }
    }

    /// Экран показанного секрета (#2375): секрет живёт полем App
    /// до закрытия; «Готово», Отмена, × и Escape очищают поле.
    pub(crate) fn connection_registered_modal(&mut self, ctx: &egui::Context) {
        let (client_id, client_secret) = self.registered_secret.clone().unwrap_or_default();
        let acked = self.connection_modal.secret_ack;
        let mut open = self.connection_modal.open;
        let outcome = widgets::modal_window(
            ctx,
            "OAuth клиент зарегистрирован",
            &mut open,
            560.0,
            |ui, _out| {
                // Янтарный баннер предупреждения (S11 #2508).
                egui::Frame::new()
                    .fill(crate::theme::alpha(crate::theme::AMBER, 26))
                    .stroke(egui::Stroke::new(
                        1.0,
                        crate::theme::alpha(crate::theme::AMBER, 170),
                    ))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("⚠")
                                    .strong()
                                    .color(crate::theme::AMBER),
                            );
                            ui.label(
                                egui::RichText::new(
                                    "Секрет показывается один раз — скопируйте и сохраните его сейчас, восстановить его позже будет невозможно.",
                                )
                                .color(crate::theme::TEXT),
                            );
                        });
                    });
                ui.add_space(12.0);
                secret_field(ui, "CLIENT_ID", &client_id);
                ui.add_space(8.0);
                secret_field(ui, "CLIENT_SECRET", &client_secret);
                ui.add_space(12.0);
                ui.checkbox(
                    &mut self.connection_modal.secret_ack,
                    "Я скопировал и сохранил секрет клиента",
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Готово",
                        primary_name: None,
                        // «Готово» недоступна до чекбокса (S11 #2508).
                        primary_enabled: acked,
                        danger_primary: false,
                        show_cancel: false,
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

    pub(crate) fn connection_delete_modal(&mut self, ctx: &egui::Context) {
        let Some((client_id, name)) = self.delete_confirm.clone() else {
            return;
        };
        let mut open = true;
        let outcome = widgets::modal_window(
            ctx,
            "⚠ Отозвать OAuth клиент",
            &mut open,
            480.0,
            |ui, _out| {
                if let Some(err) = &self.connection_error {
                    ui.label(egui::RichText::new(err.clone()).color(crate::theme::ERROR));
                    ui.add_space(12.0);
                }
                // Бокс с именем и client_id (S11 #2508).
                egui::Frame::new()
                    .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                    .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(widgets::soft_breaks(&name)).strong());
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(client_id.clone())
                                .monospace()
                                .size(12.0)
                                .color(crate::theme::TEXT_DIM),
                        );
                    });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "Все токены этого клиента будут аннулированы, и MCP-агент немедленно потеряет доступ.",
                    )
                    .color(crate::theme::TEXT_DIM),
                );
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Отозвать",
                        primary_name: None,
                        primary_enabled: self.save_pending.is_none(),
                        danger_primary: true,
                        show_cancel: true,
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
}

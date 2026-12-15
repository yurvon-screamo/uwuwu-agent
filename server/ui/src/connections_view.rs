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
fn secret_field(ui: &mut egui::Ui, label: &str, value: &str, value_color: egui::Color32) {
    widgets::field_label(ui, label);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
        .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Значение переносится внутри рамки (мягкие разрывы):
                // раньше длинный секрет распирал окно модалки шире
                // запрошенного — шапка и сепаратор обрывались на 60%.
                let w = (ui.available_width() - 92.0).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        widgets::wrap_label(
                            ui,
                            egui::RichText::new(widgets::soft_breaks(value))
                                .monospace()
                                .color(value_color),
                        );
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = egui::Button::new(
                        egui::RichText::new("Копировать")
                            .monospace()
                            .size(11.0)
                            .color(crate::theme::TEXT_DIM),
                    )
                    .fill(egui::Color32::TRANSPARENT)
                    .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(3));
                    if ui
                        .add(btn)
                        .accessible_name(format!("Копировать {label}"))
                        .clicked()
                    {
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

/// Действие строки OAuth-списка (#2531 S8).
enum ConnAction {
    None,
    TogglePause,
    Edit,
    Delete,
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
        // Верхний воздух заголовка (#2551 S2); пустое состояние без
        // кнопки в шапке — дубль с кнопкой пустой карточки (#2551 S6).
        ui.add_space(16.0);
        let count_text = widgets::plural(self.connections.len(), "клиент", "клиента", "клиентов");
        // Узкий экран: кнопка своей строкой — впритык к правому краю
        // на ширине 540 снимок расходится между адаптерами по краю.
        if ui.available_width() < 620.0 {
            ui.horizontal(|ui| {
                widgets::glitch_title(ui, "OAuth клиенты", 26.0, theme::TEXT);
                if self.connections.is_empty() {
                    widgets::count_chip(ui, &count_text, theme::TEXT_DIM);
                } else {
                    ui.label(RichText::new(&count_text).color(theme::TEXT_DIM));
                }
            });
            if !self.connections.is_empty() {
                ui.add_space(8.0);
                clicked = widgets::primary_button_named(ui, "+  Новый клиент", "＋ OAuth клиент");
            }
        } else {
            ui.horizontal(|ui| {
                widgets::glitch_title(ui, "OAuth клиенты", 26.0, theme::TEXT);
                if self.connections.is_empty() {
                    widgets::count_chip(ui, &count_text, theme::TEXT_DIM);
                } else {
                    ui.label(RichText::new(&count_text).color(theme::TEXT_DIM));
                }
                if !self.connections.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        clicked =
                            widgets::primary_button_named(ui, "+  Новый клиент", "＋ OAuth клиент");
                    });
                }
            });
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(4.0);
        if clicked {
            self.connection_modal = ConnectionModal {
                open: true,
                editing_id: None,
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
            // Load-ошибка — баннер под топбаром (C3 #2508), не инлайн-текст.
            ConnectionsLoad::Failed(_) => {}
            ConnectionsLoad::Loaded => {
                if self.connections.is_empty() {
                    ui.add_space(24.0);
                    self.connections_empty(ui);
                } else {
                    self.connections_list(ui);
                }
            }
        }
    }

    fn connections_list(&mut self, ui: &mut egui::Ui) {
        let rows = self.connections.clone();
        let mut delete: Option<(String, String)> = None;
        let mut patch: Option<(String, serde_json::Value)> = None;
        let mut edit: Option<ConnectionRow> = None;
        for c in &rows {
            match self.connection_row(ui, c) {
                ConnAction::Delete => delete = Some((c.client_id.clone(), display_name(c))),
                ConnAction::TogglePause => {
                    patch = Some((
                        c.client_id.clone(),
                        serde_json::json!({ "paused": !c.paused }),
                    ));
                }
                ConnAction::Edit => edit = Some(c.clone()),
                ConnAction::None => {}
            }
        }
        if let Some((client_id, body)) = patch {
            self.save_pending = Some(SaveKind::ConnectionPatch);
            self.api.spawn_send(
                self.tx(),
                "PATCH".into(),
                format!(
                    "/api/oauth-clients/{}",
                    crate::api::percent_encode(&client_id)
                ),
                body,
            );
        }
        if let Some(c) = edit {
            // Редактирование (#2531 S5): та же модалка, предзаполненная
            // именем; доступ — фиксированный scope эталона (read-only).
            self.connection_modal = ConnectionModal {
                open: true,
                editing_id: Some(c.client_id.clone()),
                name: c.name.clone(),
                redirect_uris: String::new(),
                scopes: scopes_text(&c),
                secret_ack: false,
            };
            self.connection_error = None;
        }
        if let Some(pair) = delete {
            self.delete_confirm = Some(pair);
            self.connection_error = None;
        }
    }

    /// Пустое состояние эталона (#2531 S8): ключ в компактном
    /// квадрате и «+ Новый клиент» внутри карточки.
    fn connections_empty(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
            .inner_margin(egui::Margin::same(24))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    egui::Frame::new()
                        .fill(theme::alpha(theme::SURFACE_HIGH, 150))
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(20.0);
                            crate::icons::key_icon(ui, 20.0);
                        });
                    ui.add_space(12.0);
                    ui.label(theme::heading("Нет OAuth клиентов", 18.0, theme::TEXT));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Зарегистрируйте первого кнопкой ниже.")
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(16.0);
                    if widgets::primary_button_named(ui, "+ Новый клиент", "＋ OAuth клиент")
                    {
                        self.connection_modal = ConnectionModal {
                            open: true,
                            editing_id: None,
                            name: String::new(),
                            redirect_uris: String::new(),
                            scopes: String::new(),
                            secret_ack: false,
                        };
                        self.registered_secret = None;
                        self.connection_error = None;
                    }
                });
            });
    }

    /// Строка подключения по эталону (#2531 S8): ключ+имя+статус,
    /// справа время и ⏸/▶ ✎ | 🗑; вторая строка — чип client_id со
    /// scope голубым. Callback в карточку не выводится.
    fn connection_row(&mut self, ui: &mut egui::Ui, c: &ConnectionRow) -> ConnAction {
        let mut action = ConnAction::None;
        let frame = egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let name = display_name(c);
                let (label, color) = if c.paused {
                    ("на паузе", theme::TEXT_DIM)
                } else if c.authorized {
                    ("активен", theme::MINT)
                } else {
                    ("отключён", theme::TEXT_DIM)
                };
                let key_color = if c.authorized && !c.paused {
                    theme::MINT
                } else {
                    theme::TEXT_DIM
                };
                // Правая группа по центру карточки эталона (#2551 S6):
                // слева вертикаль title+чипы, действия — справа по центру.
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            crate::icons::key_icon_colored(ui, 18.0, key_color);
                            ui.add_space(2.0);
                            widgets::wrap_label(
                                ui,
                                theme::heading(&widgets::soft_breaks(&name), 15.0, theme::TEXT),
                            );
                            // Статус-точка кружком пейтером, как на
                            // доске и в устройствах (#2551-ревью Common).
                            let (dot_rect, _) = ui
                                .allocate_exact_size(egui::vec2(10.0, 13.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot_rect.center(), 2.5, color);
                            ui.label(RichText::new(label).monospace().size(11.0).color(color));
                        });
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            // Чип client_id с копированием (S8), тонкая
                            // плашка эталона (#2551 S6).
                            egui::Frame::new()
                                .fill(theme::alpha(theme::SURFACE_HIGH, 150))
                                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                .corner_radius(egui::CornerRadius::same(3))
                                .inner_margin(egui::Margin::symmetric(8, 1))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(widgets::soft_breaks(&c.client_id))
                                                .monospace()
                                                .size(10.5)
                                                .color(theme::TEXT_DIM),
                                        );
                                        if crate::icons::copy_icon_button(
                                            ui,
                                            &format!("Копировать client_id: {}", c.client_id),
                                        ) {
                                            ui.ctx().copy_text(c.client_id.clone());
                                        }
                                    });
                                });
                            let scopes = scopes_text(c);
                            if !scopes.is_empty() {
                                ui.label(
                                    RichText::new(widgets::soft_breaks(&scopes))
                                        .monospace()
                                        .size(12.0)
                                        .color(theme::SKY),
                                );
                            }
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(85.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                // Отключённый клиент показывает запуск
                                // (play в круге эталона, #2551 S6).
                                let eff_paused = c.paused || !c.authorized;
                                let pause_name = if eff_paused {
                                    format!("Возобновить OAuth клиент: {name}")
                                } else {
                                    format!("Приостановить OAuth клиент: {name}")
                                };
                                if crate::icons::pause_button(ui, eff_paused, &pause_name) {
                                    action = ConnAction::TogglePause;
                                }
                                let (edit, delete) = widgets::icon_actions(
                                    ui,
                                    &format!("Редактировать OAuth клиент: {name}"),
                                    &format!("Удалить OAuth клиент: {name}"),
                                );
                                if edit {
                                    action = ConnAction::Edit;
                                } else if delete {
                                    action = ConnAction::Delete;
                                }
                            },
                        );
                        ui.add_space(10.0);
                        if let Some(rel) =
                            crate::api::relative_ru(c.updated_ms as i64, crate::api::now_ms())
                        {
                            ui.label(
                                RichText::new(rel)
                                    .monospace()
                                    .size(12.0)
                                    .color(theme::TEXT_DIM),
                            );
                        }
                    });
                });
            });
        widgets::cyber_hover(
            ui,
            frame.response.rect,
            frame.response.id,
            frame.response.hovered(),
        );
        ui.add_space(10.0);
        action
    }
    pub(crate) fn connection_register_modal(&mut self, ctx: &egui::Context) {
        if !self.connection_modal.open {
            return;
        }
        if self.registered_secret.is_some() {
            self.connection_registered_modal(ctx);
            return;
        }
        let editing = self.connection_modal.editing_id.is_some();
        // Регистрация без поля переадресации (#2531 S8): эталон поля
        // не имеет; живой DCR требует хоть один URI — уходит
        // loopback по умолчанию (агенты регистрируются своим DCR
        // со своим callback; отклонение — в отчёте S8).
        let can_register =
            !self.connection_modal.name.trim().is_empty() && self.save_pending.is_none();
        let title = if editing {
            "Редактировать OAuth клиент"
        } else {
            "Новый OAuth клиент"
        };
        let outcome = widgets::modal_window(
            ctx,
            title,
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
                // Доступ — read-only на всю ширину (#2531 S8):
                // tool:write голубой слева, «Единственный доступ»
                // приглушённо справа (justify-between эталона).
                field(ui, "Доступ", |ui, lab| {
                    egui::Frame::new()
                        .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                        .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("tool:write")
                                        .monospace()
                                        .color(crate::theme::SKY),
                                )
                                .labelled_by(lab);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("Единственный доступ")
                                                .color(crate::theme::TEXT_DIM),
                                        );
                                    },
                                );
                            });
                        });
                });
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: if editing {
                            "Сохранить"
                        } else {
                            "Зарегистрировать"
                        },
                        primary_name: None,
                        primary_enabled: can_register,
                        danger_primary: false,
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can_register {
            let name = self.connection_modal.name.trim().to_string();
            if let Some(client_id) = self.connection_modal.editing_id.clone() {
                // Правка (#2531 S5): только имя (scope в модалке —
                // фиксированный read-only эталона); пауза — кнопкой
                // строки списка, не отсюда.
                self.save_pending = Some(SaveKind::ConnectionPatch);
                self.connection_error = None;
                self.api.spawn_send(
                    self.tx(),
                    "PATCH".into(),
                    format!(
                        "/api/oauth-clients/{}",
                        crate::api::percent_encode(&client_id)
                    ),
                    serde_json::json!({ "name": name }),
                );
            } else {
                self.save_pending = Some(SaveKind::Connection);
                self.connection_error = None;
                let mut payload = serde_json::json!({
                    "redirect_uris": ["http://127.0.0.1/callback"],
                });
                if !name.is_empty() {
                    payload["name"] = serde_json::json!(name);
                }
                payload["scopes"] = serde_json::json!("tool:write");
                self.api.spawn_register_connection(self.tx(), payload);
            }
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
        let mut done_clicked = false;
        let outcome = widgets::modal_window(
            ctx,
            "OAuth клиент создан",
            &mut open,
            560.0,
            |ui, _out| {
                // Янтарный баннер (#2531 S8): иконка и текст янтарные,
                // текст переносится (раньше одна строка распирала
                // окно шире запрошенного и шапка обрывалась).
                egui::Frame::new()
                    .fill(crate::theme::alpha(crate::theme::AMBER, 26))
                    .stroke(egui::Stroke::new(
                        1.0,
                        crate::theme::alpha(crate::theme::AMBER, 170),
                    ))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            crate::icons::warning_icon_colored(ui, 16.0, crate::theme::AMBER);
                            ui.add_space(2.0);
                            widgets::wrap_label(
                                ui,
                                egui::RichText::new(
                                    "Секрет показывается один раз — скопируйте и сохраните его сейчас, восстановить его позже будет невозможно.",
                                )
                                .color(crate::theme::AMBER),
                            );
                        });
                    });
                ui.add_space(12.0);
                secret_field(ui, "CLIENT ID", &client_id, crate::theme::TEXT);
                ui.add_space(8.0);
                secret_field(ui, "CLIENT SECRET", &client_secret, crate::theme::MINT);
                ui.add_space(12.0);
                widgets::checkbox_row(
                    ui,
                    &mut self.connection_modal.secret_ack,
                    "Я скопировал и сохранил секрет клиента",
                    "Я скопировал и сохранил секрет клиента",
                );
            },
            |ui, _out| {
                // «Готово» приглушённо-мятная (S8): своя кнопка вместо
                // ярко-мятной primary эталона регистрации.
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let alpha = if acked { 150u8 } else { 95u8 };
                    let btn = egui::Button::new(
                        egui::RichText::new("Готово").color(crate::theme::ON_MINT),
                    )
                    .fill(crate::theme::alpha(crate::theme::MINT, alpha))
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(egui::CornerRadius::same(4))
                    .min_size(egui::vec2(0.0, 34.0));
                    if ui.add(btn).clicked() && acked {
                        done_clicked = true;
                    }
                });
            },
        );
        let _ = outcome;
        self.connection_modal.open = open;
        if done_clicked || !open {
            self.connection_modal.open = false;
            self.registered_secret = None;
            self.connection_modal.name.clear();
            self.connection_modal.redirect_uris.clear();
            self.connection_modal.scopes.clear();
            self.connection_modal.editing_id = None;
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
            "⚠ Отозвать OAuth клиент?",
            &mut open,
            480.0,
            |ui, _out| {
                if let Some(err) = &self.connection_error {
                    ui.label(egui::RichText::new(err.clone()).color(crate::theme::ERROR));
                    ui.add_space(12.0);
                }
                // Плашка клиента на всю ширину одной строкой (#2531 S8):
                // имя слева, client_id справа моноширинно.
                egui::Frame::new()
                    .fill(crate::theme::alpha(crate::theme::SURFACE_LOW, 190))
                    .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(theme::heading(
                                &widgets::soft_breaks(&name),
                                14.0,
                                crate::theme::TEXT,
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(widgets::soft_breaks(&client_id))
                                            .monospace()
                                            .size(12.0)
                                            .color(crate::theme::TEXT_DIM),
                                    );
                                },
                            );
                        });
                    });
                ui.add_space(10.0);
                // Предупреждение эталона: scope голубой в тексте (S8).
                let mut job = egui::text::LayoutJob::default();
                let mut push = |text: &str, color: egui::Color32| {
                    use egui::text::{ByteIndex, LayoutSection};
                    let start = job.text.len();
                    job.text.push_str(text);
                    job.sections.push(LayoutSection {
                        leading_space: 0.0,
                        byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
                        format: egui::TextFormat {
                            font_id: egui::FontId::proportional(14.0),
                            color,
                            ..Default::default()
                        },
                    });
                };
                push(
                    "Все токены этого клиента будут аннулированы, и MCP-агент немедленно потеряет доступ ",
                    crate::theme::TEXT_DIM,
                );
                push("tool:write", crate::theme::SKY);
                push(".", crate::theme::TEXT_DIM);
                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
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
                        danger_outline: false,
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

//! Экран устройств контура (#2415): глобальный список по макетам
//! Stitch — счётчик, строки с пилюлей статуса и относительным
//! временем, честное пустое состояние. Состояния чтения —
//! `DevicesLoad` по образцу экрана проектов (#2416).

use super::app::{App, DeviceDisconnect, DeviceModal, DevicesLoad, SaveKind};
use crate::api::DeviceRow;
use crate::app_views::content_width;
use crate::fields::field;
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
                        // Боковой запас 12pt на узкой ширине (#2415
                        // ревью): на 390px колонка впритык срезала
                        // eyebrow и заголовок у левого края.
                        let avail = ui.available_width();
                        let w = content_width(avail).min((avail - 32.0).max(200.0));
                        let side = ((avail - w) / 2.0).max(0.0);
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
        match &self.devices_load {
            DevicesLoad::Loading => {
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            // Load-ошибка — баннер под топбаром (C3 #2508), не инлайн-текст.
            DevicesLoad::Failed(_) => {}
            DevicesLoad::Loaded => {
                let n = self.devices.len();
                let count = widgets::plural(n, "устройство", "устройства", "устройств");
                let mut connect = false;
                // Узкая ширина: кнопки второй строкой под заголовком —
                // в один ряд с названием и счётчиком не влезают (#2475 тест-фикс).
                let narrow = ui.available_width() < 560.0;
                let title = |ui: &mut egui::Ui| {
                    // Глифа ⟐ макета в шрифте UI нет (тофу, урок попапа
                    // #2416): заголовок без него, как у целей.
                    widgets::glitch_title(ui, "Устройства", 26.0, theme::TEXT);
                    // Счётчик пустого состояния — тег в рамке (#2531 S8).
                    if self.devices.is_empty() {
                        widgets::count_chip(ui, &count, theme::TEXT_DIM);
                    } else {
                        ui.label(RichText::new(&count).color(theme::TEXT_DIM));
                    }
                };
                // Пустое состояние (#2551 S6): кнопки в шапке нет —
                // единственная кнопка внутри пустой карточки.
                if narrow {
                    ui.horizontal(|ui| title(ui));
                    if !self.devices.is_empty() {
                        ui.add_space(8.0);
                        connect = widgets::primary_button_named(
                            ui,
                            "+ Подключить",
                            "Подключить устройство",
                        );
                    }
                } else {
                    ui.horizontal(|ui| {
                        title(ui);
                        if !self.devices.is_empty() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    connect = widgets::primary_button_named(
                                        ui,
                                        "+ Подключить",
                                        "Подключить устройство",
                                    );
                                },
                            );
                        }
                    });
                }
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
            url: String::new(),
            is_default: false,
            enabled: true,
            projects: Vec::new(),
            error: None,
        };
    }

    /// Пустое состояние макета (#2415): только при Loaded и пустом
    /// списке — сбой чтения сюда не попадает (DevicesLoad::Failed).
    fn devices_empty(&mut self, ui: &mut egui::Ui) {
        // Пустое состояние эталона (#2531 S8): внешняя карточка с
        // рамкой, иконка стойки в квадратной рамке, «+ Подключить».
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
                            crate::icons::device_icon(ui, 20.0);
                        });
                    ui.add_space(12.0);
                    ui.label(theme::heading(
                        "Нет подключённых устройств",
                        18.0,
                        theme::TEXT,
                    ));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Подключите локальную машину или удалённый сервер, \
                             чтобы отслеживать их статус в контуре.",
                        )
                        .color(theme::TEXT_DIM),
                    );
                    ui.add_space(16.0);
                    if widgets::primary_button_named(
                        ui,
                        "+ Подключить устройство",
                        "Подключить устройство",
                    ) {
                        self.open_new_device();
                    }
                });
            });
    }

    fn devices_list(&mut self, ui: &mut egui::Ui) {
        let now = self.devices_now();
        let mut edit: Option<DeviceRow> = None;
        let mut disconnect: Option<DeviceRow> = None;
        let mut spawn_settings = false;
        for d in self.devices.clone() {
            match self.device_row(ui, &d, now) {
                DeviceAction::Edit => edit = Some(d.clone()),
                DeviceAction::Disconnect => disconnect = Some(d.clone()),
                DeviceAction::SpawnSettings => spawn_settings = true,
                DeviceAction::None => {}
            }
        }
        if spawn_settings {
            self.spawn_settings_modal.open = true;
            self.spawn_settings_modal.loaded = false;
            self.spawn_settings_modal.error = None;
            self.api.spawn_spawn_settings(self.tx());
        }
        if let Some(d) = edit {
            self.device_modal = DeviceModal {
                open: true,
                id: Some(d.id),
                name: d.name.clone(),
                spec: d.spec.clone(),
                url: d.url.clone(),
                is_default: d.is_default,
                enabled: d.enabled,
                projects: d.projects.clone(),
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
        // Карточка — 100% доступной ширины на любой ширине (S10 #2508):
        // allocation с точной шириной (set_width внутри фрейма
        // растягивал карточку на весь рост колонки скролла).
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let frame = egui::Frame::new()
                    .fill(theme::alpha(theme::SURFACE_LOW, 175))
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        // Узкая ширина — мобильная раскладка макета: имя и
                        // пилюля переносятся внутри карточки, время и иконки
                        // — своей строкой; длинные значения не вылезают за
                        // экран (#2415 приёмка, состояние devices-mobile-long).
                        if ui.available_width() < 620.0 {
                            self.device_row_narrow(ui, d, now_ms, &mut action);
                        } else {
                            self.device_row_wide(ui, d, now_ms, &mut action);
                        }
                    });
                widgets::cyber_hover(
                    ui,
                    frame.response.rect,
                    frame.response.id,
                    frame.response.hovered(),
                );
            },
        );
        ui.add_space(10.0);
        action
    }

    fn device_row_wide(
        &self,
        ui: &mut egui::Ui,
        d: &DeviceRow,
        now_ms: i64,
        action: &mut DeviceAction,
    ) {
        ui.horizontal(|ui| {
            let icon_color = if d.online {
                theme::MINT
            } else {
                theme::TEXT_DIM
            };
            crate::icons::device_icon_colored(ui, 24.0, icon_color);
            ui.add_space(6.0);
            self.device_name(ui, d);
            // Время и иконки — справа (S10 #2508); кнопка «Модели
            // спавна» — отклонение S0-3 на карточке (живой маршрут
            // #2475), вторичная кнопка перед временем.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.device_icons(ui, d, action);
                ui.add_space(10.0);
                ui.label(
                    RichText::new(relative_seen(d.last_seen_ms, now_ms))
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(10.0);
                if spawn_button(ui) {
                    *action = DeviceAction::SpawnSettings;
                }
            });
        });
        ui.add_space(2.0);
        // Эталон devices: под именем только конфигурация (URL — в
        // модалке редактирования, на карточке его нет, #2531 S8).
        widgets::wrap_label(
            ui,
            RichText::new(widgets::soft_breaks(&d.spec)).color(theme::TEXT_DIM),
        );
    }

    fn device_row_narrow(
        &self,
        ui: &mut egui::Ui,
        d: &DeviceRow,
        now_ms: i64,
        action: &mut DeviceAction,
    ) {
        ui.horizontal_wrapped(|ui| {
            let icon_color = if d.online {
                theme::MINT
            } else {
                theme::TEXT_DIM
            };
            crate::icons::device_icon_colored(ui, 24.0, icon_color);
            ui.add_space(6.0);
            self.device_name(ui, d);
        });
        ui.add_space(2.0);
        widgets::wrap_label(
            ui,
            RichText::new(widgets::soft_breaks(&d.spec)).color(theme::TEXT_DIM),
        );
        ui.add_space(6.0);
        // Нижняя строка эталона (#2531 S8): время — ПО ЛЕВОМУ краю,
        // иконки справа единым хелпером (✎ | спавн | 🗑 не инвертированы).
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(relative_seen(d.last_seen_ms, now_ms))
                    .monospace()
                    .size(12.0)
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.device_icons(ui, d, action);
                ui.add_space(10.0);
                if spawn_button(ui) {
                    *action = DeviceAction::SpawnSettings;
                }
            });
        });
    }

    fn device_name(&self, ui: &mut egui::Ui, d: &DeviceRow) {
        widgets::wrap_label(
            ui,
            theme::heading(&widgets::soft_breaks(&d.name), 17.0, theme::TEXT),
        );
        // Статусы — прямоугольные 3px теги с цветной точкой (S10 #2508).
        let (label, pill) = if d.online {
            ("онлайн", theme::pill(theme::MINT))
        } else {
            ("не в сети", theme::pill_dim())
        };
        status_tag(ui, label, &pill);
        // Бейджа «дефолт» на карточке нет (#2531 S0-3): выбор
        // устройства по умолчанию живёт в модалке редактирования.
        if !d.enabled {
            status_tag(ui, "выключено", &theme::pill_dim());
        }
    }

    fn device_icons(&self, ui: &mut egui::Ui, d: &DeviceRow, action: &mut DeviceAction) {
        // Единый хелпер порядка (#2531 S2): ✎ слева, |, 🗑 справа —
        // вызывающий держит ряд в RTL-прижатии к правому краю.
        let (edit, disconnect) = widgets::icon_actions(
            ui,
            &format!("Редактировать устройство: {}", d.name),
            &format!("Отключить устройство: {}", d.name),
        );
        if edit {
            *action = DeviceAction::Edit;
        } else if disconnect {
            *action = DeviceAction::Disconnect;
        }
    }
}

/// Тег статуса устройства: рамка 3px и цветная точка перед текстом.
fn status_tag(ui: &mut egui::Ui, text: &str, pill: &theme::Pill) {
    // Тонкая плашка эталона вровень с заголовком (#2551 S6): точка
    // кружком пейтером, текстовый буллет сидел ниже базовой линии.
    egui::Frame::new()
        .fill(pill.bg)
        .stroke(egui::Stroke::new(1.0, pill.border))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 2.5, pill.fg);
                ui.label(RichText::new(text).size(11.0).color(pill.fg));
            });
        });
}

enum DeviceAction {
    None,
    Edit,
    Disconnect,
    /// «Модели спавна» на карточке — отклонение S0-3 (#2531).
    SpawnSettings,
}

/// Вторичная кнопка «Модели спавна» строки действий карточки
/// (отклонение S0-3): компактная ghost-кнопка 26px по токенам.
fn spawn_button(ui: &mut egui::Ui) -> bool {
    let btn = egui::Button::new(RichText::new("Модели спавна").size(12.0).color(theme::TEXT))
        .fill(egui::Color32::TRANSPARENT)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(3))
        .min_size(egui::vec2(0.0, 26.0));
    ui.add(btn).clicked()
}

impl App {
    /// Модалка подключения/редактирования устройства (#2415):
    /// тот же хром переиспользуется в обоих вариантах макета;
    /// сохранение — `save_pending` (#2368), ошибка — внутри окна.
    pub(crate) fn device_modal(&mut self, ctx: &egui::Context) {
        if !self.device_modal.open {
            return;
        }
        let editing = self.device_modal.id.is_some();
        let title = crate::fields::modal_title(
            editing,
            "Подключить устройство",
            "Редактировать устройство",
        );
        let url = self.device_modal.url.trim();
        let url_ok = url.is_empty() || url.starts_with("http://") || url.starts_with("https://");
        let can = !self.device_modal.name.trim().is_empty()
            && !self.device_modal.spec.trim().is_empty()
            && url_ok
            && self.save_pending.is_none();
        let error = self.device_modal.error.clone();
        let project_names: Vec<String> = self.projects.iter().map(|p| p.name.clone()).collect();
        let outcome = widgets::modal_window(
            ctx,
            title,
            &mut self.device_modal.open,
            560.0,
            |ui, _out| {
                field(ui, "Имя устройства", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.device_modal.name)
                            .hint_text("worker-gpu-02")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Конфигурация", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.device_modal.spec)
                            .hint_text("Ubuntu 24.04 · 32 GB RAM")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                field(ui, "Адрес исполнителя", |ui, lab| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.device_modal.url)
                            .hint_text("https://opencode.example.net")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(lab);
                });
                ui.horizontal(|ui| {
                    crate::widgets::checkbox_inline(
                        ui,
                        &mut self.device_modal.is_default,
                        "Устройство по умолчанию",
                    );
                    ui.add_space(16.0);
                    crate::widgets::checkbox_inline(ui, &mut self.device_modal.enabled, "Включено");
                });
                if self.device_modal.id.is_some() && !project_names.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Проекты на этом устройстве").color(crate::theme::TEXT));
                    for name in &project_names {
                        let mut checked = self.device_modal.projects.contains(name);
                        if crate::widgets::checkbox_inline(ui, &mut checked, name).changed() {
                            if checked {
                                self.device_modal.projects.push(name.clone());
                            } else {
                                self.device_modal.projects.retain(|p| p != name);
                            }
                        }
                    }
                }
                if let Some(err) = &error {
                    ui.label(egui::RichText::new(err).color(crate::theme::ERROR));
                    ui.add_space(8.0);
                }
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: if editing {
                            "Сохранить"
                        } else {
                            "Подключить"
                        },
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
            self.save_pending = Some(SaveKind::Device);
            let editing = self.device_modal.id.is_some();
            let mut body = serde_json::json!({
                "name": self.device_modal.name.trim(),
                "spec": self.device_modal.spec.trim(),
                "url": self.device_modal.url.trim(),
                "is_default": self.device_modal.is_default,
            });
            if editing {
                body["enabled"] = serde_json::json!(self.device_modal.enabled);
                body["projects"] = serde_json::json!(self.device_modal.projects);
            }
            match self.device_modal.id {
                Some(id) => self.api.spawn_send(
                    self.tx(),
                    "PATCH".into(),
                    format!("/api/devices/{id}"),
                    body,
                ),
                None => self
                    .api
                    .spawn_send(self.tx(), "POST".into(), "/api/devices".into(), body),
            }
        }
    }

    /// Подтверждение жёсткого отключения устройства (#2415):
    /// закрывается только по `Done(Ok)` со своим `SaveKind`;
    /// текст предупреждения — дословно из макета.
    pub(crate) fn device_disconnect_modal(&mut self, ctx: &egui::Context) {
        if !self.device_disconnect.open {
            return;
        }
        let name = self.device_disconnect.name.clone();
        let error = self.device_disconnect.error.clone();
        let confirm_enabled = self.save_pending.is_none();
        let outcome = widgets::modal_window(
            ctx,
            "⚠ Отключить устройство?",
            &mut self.device_disconnect.open,
            560.0,
            |ui, _out| {
                // Большой ⚠ по центру тела нет (#2531 S8): одна
                // красная иконка в заголовке (modal_header).
                // Имя устройства — моноширинным жирным в предложении (S10 #2508).
                let mut job = egui::text::LayoutJob::default();
                // Текст приглушённый, белое — только имя (#2551 S6).
                let mut push = |text: &str, mono: bool| {
                    use egui::text::{ByteIndex, LayoutSection};
                    let start = job.text.len();
                    job.text.push_str(text);
                    job.sections.push(LayoutSection {
                        leading_space: 0.0,
                        byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
                        format: egui::TextFormat {
                            font_id: if mono {
                                egui::FontId::monospace(14.0)
                            } else {
                                egui::FontId::proportional(14.0)
                            },
                            color: if mono {
                                crate::theme::TEXT
                            } else {
                                crate::theme::TEXT_DIM
                            },
                            ..Default::default()
                        },
                    });
                };
                push("Устройство ", false);
                push(&name, true);
                push(
                    " будет удалено из контура. Активные локальные сессии на этом узле потеряют доступ.",
                    false,
                );
                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                if let Some(err) = &error {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(err).color(crate::theme::ERROR));
                }
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Отключить",
                        primary_name: None,
                        primary_enabled: confirm_enabled,
                        danger_primary: true,
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary {
            self.save_pending = Some(SaveKind::DeviceDisconnect);
            let id = self.device_disconnect.id;
            self.api.spawn_send(
                self.tx(),
                "DELETE".into(),
                format!("/api/devices/{id}"),
                serde_json::json!({}),
            );
        }
    }

    /// Редактор карт моделей спавна (#2475): три алиаса текстом и
    /// назначения агентов выпадающими списками; применяется со
    /// следующего старта сервера (карты читаются на буте).
    pub(crate) fn spawn_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.spawn_settings_modal.open {
            return;
        }
        let loaded = self.spawn_settings_modal.loaded;
        let can = loaded
            && !self.spawn_settings_modal.flash.trim().is_empty()
            && !self.spawn_settings_modal.common.trim().is_empty()
            && !self.spawn_settings_modal.smart.trim().is_empty()
            && self.save_pending.is_none();
        let error = self.spawn_settings_modal.error.clone();
        let outcome = widgets::modal_window(
            ctx,
            "Модели спавна",
            &mut self.spawn_settings_modal.open,
            560.0,
            |ui, _out| {
                if !loaded {
                    ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
                    return;
                }
                for (label, value) in [
                    ("Алиас flash", &mut self.spawn_settings_modal.flash),
                    ("Алиас common", &mut self.spawn_settings_modal.common),
                    ("Алиас smart", &mut self.spawn_settings_modal.smart),
                ] {
                    field(ui, label, |ui, lab| {
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .hint_text("provider/model#variant")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(lab);
                    });
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Назначения агентов").color(theme::TEXT));
                for (agent, alias) in self.spawn_settings_modal.assignments.iter_mut() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(agent.clone()).color(theme::TEXT_DIM));
                        let resp = egui::ComboBox::from_id_salt(format!("spawn-asn-{agent}"))
                            .selected_text(alias.clone())
                            .show_ui(ui, |ui| {
                                for option in ["flash", "common", "smart"] {
                                    ui.selectable_value(alias, option.to_string(), option);
                                }
                            })
                            .response;
                        crate::widgets::combo_chevron(ui, resp.rect);
                        resp.accessible_name(format!("Назначение: {agent}"));
                    });
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Применится после перезапуска сервера.").color(theme::TEXT_DIM),
                );
                if let Some(err) = &error {
                    ui.label(egui::RichText::new(err).color(crate::theme::ERROR));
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
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can {
            self.save_pending = Some(SaveKind::SpawnSettings);
            let aliases = serde_json::json!({
                "flash": self.spawn_settings_modal.flash.trim(),
                "common": self.spawn_settings_modal.common.trim(),
                "smart": self.spawn_settings_modal.smart.trim(),
            });
            let assignments: serde_json::Map<String, serde_json::Value> = self
                .spawn_settings_modal
                .assignments
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::json!(v)))
                .collect();
            let body = serde_json::json!({
                "aliases": aliases,
                "assignments": assignments,
            });
            self.api.spawn_send(
                self.tx(),
                "PATCH".into(),
                "/api/spawn-settings".into(),
                body,
            );
        }
    }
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

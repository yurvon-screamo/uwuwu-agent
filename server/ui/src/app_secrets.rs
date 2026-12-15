//! Вкладка «Секреты» (#2507): список секретов проекта без значений,
//! показ значения — только явным reveal, копирование — только из
//! показанного состояния. Состояния чтения — `SecretsLoad`.

use super::app::{App, Screen, SecretModal, SecretsLoad};
use crate::api::SecretRow;
use crate::app_secrets_rows::SecretAction;
use crate::app_views::page_scroll;
use crate::theme;
use crate::widgets;
use egui::RichText;

impl App {
    pub(crate) fn secrets_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "secrets-page-scroll", |ui| {
                    self.secrets_body(ui);
                });
            });
    }

    fn secrets_body(&mut self, ui: &mut egui::Ui) {
        ui.add_space(20.0);
        match &self.secrets_load {
            SecretsLoad::Loading => {
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            // Load-ошибка — баннер под топбаром, не инлайн-текст.
            SecretsLoad::Failed(_) => {}
            SecretsLoad::Loaded => {
                let mut create = false;
                let title = |ui: &mut egui::Ui| {
                    ui.label(
                        RichText::new("Секреты")
                            .size(26.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    let count =
                        widgets::plural(self.secrets.len(), "секрет", "секрета", "секретов");
                    ui.label(RichText::new(count).color(theme::TEXT_DIM));
                };
                if ui.available_width() < 560.0 {
                    // Мобилка эталона (#2551 S6): «+ Новый» в правом
                    // углу строки заголовка, не отдельной строкой.
                    ui.horizontal(|ui| {
                        title(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            create = widgets::primary_button_named(ui, "+ Новый", "Новый секрет");
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        title(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            create =
                                widgets::primary_button_named(ui, "+ Новый секрет", "Новый секрет");
                        });
                    });
                }
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(12.0);
                if self.secrets.is_empty() {
                    // Пустое состояние эталона (#2551 S6): одна
                    // компактная плашка с приглушённой строкой.
                    egui::Frame::new()
                        .fill(theme::alpha(theme::SURFACE_LOW, 175))
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(16, 18))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("В проекте пока нет секретов")
                                        .color(theme::TEXT_DIM),
                                );
                            });
                        });
                } else {
                    self.secrets_list(ui);
                }
                if create {
                    self.open_new_secret();
                }
            }
        }
    }

    fn secrets_list(&mut self, ui: &mut egui::Ui) {
        let mut action: Option<(SecretAction, SecretRow)> = None;
        for row in self.secrets.clone() {
            let a = self.secret_row(ui, &row);
            if !matches!(a, SecretAction::None) {
                action = Some((a, row));
            }
        }
        let Some((action, row)) = action else { return };
        match action {
            SecretAction::Reveal => {
                // In-flight по ключу: повторный клик до ответа — no-op
                // (одно событие показа в логе, ревью #2507).
                if self.revealing.insert(row.key.clone()) {
                    self.api
                        .spawn_secret_reveal(self.tx(), self.project.clone(), row.key.clone());
                }
            }
            SecretAction::Hide => {
                self.revealed.remove(&row.key);
            }
            SecretAction::Copy => {
                // Копия у скрытого секрета одним нажатием (#2551-ревью):
                // значение запрашивается reveal, а в буфер уходит
                // сразу по приходу (on_secret_revealed), не вторым кликом.
                if let Some(v) = self.revealed.get(&row.key).cloned() {
                    ui.ctx().copy_text(v);
                } else {
                    self.copy_after_reveal.insert(row.key.clone());
                    if self.revealing.insert(row.key.clone()) {
                        self.api.spawn_secret_reveal(
                            self.tx(),
                            self.project.clone(),
                            row.key.clone(),
                        );
                    }
                }
            }
            SecretAction::Edit => self.open_edit_secret(&row),
            SecretAction::Delete => {
                self.secret_delete = Some(row.key.clone());
                self.secret_delete_error = None;
            }
            SecretAction::None => {}
        }
    }

    pub(crate) fn open_new_secret(&mut self) {
        self.secret_modal = SecretModal {
            open: true,
            editing: false,
            name: String::new(),
            description: String::new(),
            value: String::new(),
            replace_value: false,
            show_value: false,
            error: None,
        };
    }

    pub(crate) fn open_edit_secret(&mut self, row: &SecretRow) {
        self.secret_modal = SecretModal {
            open: true,
            editing: true,
            name: row.key.clone(),
            description: row.description.clone().unwrap_or_default(),
            value: String::new(),
            replace_value: false,
            show_value: false,
            error: None,
        };
    }

    /// Пришёл список секретов (#2507): ключи, пропавшие из списка,
    /// выбрасываются из карты показанных; значения не освежаются.
    pub(crate) fn on_secrets_list(&mut self, list: Vec<SecretRow>) {
        self.secrets_in_flight = false;
        self.poll_in_flight = false;
        self.revealed
            .retain(|k, _| list.iter().any(|r| &r.key == k));
        self.secrets = list;
        self.secrets_load = SecretsLoad::Loaded;
    }

    /// Ошибка чтения списка секретов (#2507): отдельный канал —
    /// экран Failed с повтором через баннер, 401 уходит на Login.
    pub(crate) fn on_secrets_failed(&mut self, e: String) {
        self.secrets_in_flight = false;
        self.poll_in_flight = false;
        if e.starts_with("HTTP 401") && self.screen != Screen::Login {
            self.enter_login_on_401();
        } else {
            self.secrets_load = SecretsLoad::Failed(e);
        }
    }

    /// Ошибка мутации секрета (#2507): текст ошибки — в модалку;
    /// 404 на DELETE — «уже удалён»: окно закрыто, список перечитан.
    pub(crate) fn on_secret_done_error(&mut self, kind: super::app::SaveKind, e: &str) {
        use super::app::SaveKind;
        match kind {
            SaveKind::Secret => {
                self.secret_modal.error = Some(crate::api::secret_mutation_error_text(e));
            }
            SaveKind::SecretDelete => {
                if e.starts_with("HTTP 404") {
                    if let Some(k) = self.secret_delete.take() {
                        self.revealed.remove(&k);
                    }
                    self.secret_delete_error = None;
                    self.refresh_secrets();
                } else {
                    self.secret_delete_error = Some(crate::api::secret_mutation_error_text(e));
                }
            }
            _ => {}
        }
    }

    /// Исход reveal (#2507): значение живёт только в карте показанных
    /// до скрытия/сброса (решение 2 плана).
    pub(crate) fn on_secret_revealed(
        &mut self,
        ctx: &egui::Context,
        project: &str,
        key: &str,
        result: Result<String, String>,
    ) {
        self.revealing.remove(key);
        // Ответ проекта, ушедшего со сменой переключателя, не класть
        // в карту нового проекта под тем же ключом (ревью #2507).
        if project != self.project {
            self.copy_after_reveal.remove(key);
            return;
        }
        match result {
            Ok(value) => {
                // Клик «Копировать» до reveal: в буфер одним нажатием
                // по приходу значения (#2551-ревью).
                if self.copy_after_reveal.remove(key) {
                    ctx.copy_text(value.clone());
                }
                self.revealed.insert(key.to_string(), value);
            }
            Err(e) => {
                self.copy_after_reveal.remove(key);
                if e.starts_with("HTTP 401") && self.screen != Screen::Login {
                    self.enter_login_on_401();
                } else {
                    self.status_line =
                        format!("Ошибка: {}", crate::api::secret_mutation_error_text(&e));
                }
            }
        }
    }
}

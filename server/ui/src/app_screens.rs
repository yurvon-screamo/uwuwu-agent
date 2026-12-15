//! Экраны Login и Projects общего UI (#2416): вход частью приложения
//! (не отдельный HTML) и общий список проектов по макету Stitch.
//! Данные реальные (NFT-1): поле «Логин», счётчик попыток и бейдж
//! «активен» не рендерятся — таких данных у сервера нет (план #2416).

use super::app::{App, ProjectsLoad, Screen};
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

impl App {
    /// Экран входа (#2416, split-screen эталона S3 #2508): левая
    /// панель surface-container-low с брендом сверху, формой и
    /// подписью снизу; правая часть — орбы. Только пароль (бэкенд
    /// знает пароль из env), Enter отправляет. Мобильная ширина:
    /// тёмный блок формы сверху, орбы ниже.
    pub(crate) fn login_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                let total = ui.available_width();
                let wide = total >= 900.0;
                if wide {
                    let left_w = (total / 3.0).clamp(320.0, 520.0);
                    let h = ui.available_height();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let panel = egui::Frame::new()
                            .fill(theme::SURFACE_LOW)
                            .inner_margin(egui::Margin::same(32))
                            .show(ui, |ui| {
                                ui.set_width(left_w - 64.0);
                                ui.set_min_height((h - 64.0).max(0.0));
                                self.login_panel(ui, true);
                            });
                        let edge = panel.response.rect.right();
                        let panel_rect = panel.response.rect;
                        let right_w = (total - left_w).max(0.0);
                        let (rect, _resp) =
                            ui.allocate_exact_size(egui::vec2(right_w, h), egui::Sense::hover());
                        // Орбы геометрии ПОЛНОГО экрана, клип — по правой
                        // панели (#2531 S1-ревью): от прямоугольника панели
                        // радиусы мельче эталонных сфер входа в ~1.5 раза.
                        let painter = ui.painter().with_clip_rect(rect);
                        let full = egui::Rect::from_min_size(
                            egui::pos2(0.0, rect.top()),
                            egui::vec2(total, h),
                        );
                        crate::backdrop::paint_scaled(&painter, full, 3.4, 2.2);
                        // Вертикальный 1px-разделитель панели — поверх
                        // фона (#2531 S3): раньше фон перекрывал кромку.
                        ui.painter().line_segment(
                            [
                                egui::pos2(edge, panel_rect.top()),
                                egui::pos2(edge, panel_rect.bottom()),
                            ],
                            egui::Stroke::new(1.0, theme::BORDER),
                        );
                    });
                } else {
                    // Мобильная: форма сверху на всю ширину (#2531 S3:
                    // панель без чёрной полосы справа), квадрат орб ниже.
                    egui::Frame::new()
                        .fill(theme::SURFACE_LOW)
                        .inner_margin(egui::Margin::same(24))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.login_panel(ui, false);
                        });
                    let h = ui.available_height().max(160.0);
                    let (rect, _resp) =
                        ui.allocate_exact_size(egui::vec2(total, h), egui::Sense::hover());
                    // Геометрия полного окна под клипом нижней области.
                    let painter = ui.painter().with_clip_rect(rect);
                    let full = egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(total, rect.bottom()),
                    );
                    crate::backdrop::paint_scaled(&painter, full, 3.4, 2.2);
                }
            });
    }

    /// Содержимое левой панели входа: бренд, форма, подпись контура.
    fn login_panel(&mut self, ui: &mut egui::Ui, wide: bool) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                // Бренд эталона (#2551 S2): маленький ромб + UWUWU
                // капсом с разрядкой (пробелы между буквами).
                crate::icons::diamond_icon(ui, 10.0, theme::MINT);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("U W U W U")
                        .monospace()
                        .size(11.0)
                        .color(theme::MINT),
                );
            });
            if wide {
                ui.add_space(((ui.available_height() - 320.0) / 2.0).clamp(16.0, 260.0));
            } else {
                ui.add_space(28.0);
            }
            let w = 320.0f32.min(ui.available_width());
            // Единая левая направляющая (#2551 S2): форма начинается
            // там же, где бренд, и на мобилке, и на десктопе.
            let side = 0.0;
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    widgets::glitch_title(ui, "Вход", 28.0, theme::TEXT);
                    ui.add_space(16.0);
                    self.login_form(ui);
                });
            });
            if wide {
                ui.add_space((ui.available_height() - 24.0).max(12.0));
            } else {
                ui.add_space(28.0);
            }
            ui.label(
                RichText::new("UWUWU // КОНТУР УПРАВЛЕНИЯ")
                    .monospace()
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
        });
    }

    /// Поле пароля с глазом, алерт-бокс ошибки и кнопка экрана
    /// входа (#2416, S3 #2508): красная рамка поля при ошибке,
    /// «Войти →» / «Повторить вход →» во всю ширину формы.
    fn login_form(&mut self, ui: &mut egui::Ui) {
        // Подпись поля входа эталона — капсом («ПАРОЛЬ», login_error),
        // в отличие от обычных подписей модалок (#2551 S2).
        let lab = ui.label(RichText::new("ПАРОЛЬ").size(11.0).color(theme::TEXT_DIM));
        let has_error = self.login_error.is_some();
        // Поле с глазом внутри рамки (L2 #2508-ревью): рамка окрашена
        // в красный макета при ошибке всегда, не только в фокусе;
        // глаз — внутри поля справа, не снаружи.
        let resp = egui::Frame::new()
            .fill(theme::FIELD_BG)
            .stroke(egui::Stroke::new(
                1.0,
                if has_error {
                    theme::ERROR
                } else {
                    theme::BORDER
                },
            ))
            .corner_radius(egui::CornerRadius::same(3))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let w = ui.available_width();
                // Контент по центру высоты поля (#2551 S2), не прижат вверх.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let edit = egui::TextEdit::singleline(&mut self.login_password)
                        // #2524: внешний Frame выше — единственная рамка;
                        // собственный фрейм TextEdit давал «парад рамок».
                        .frame(egui::Frame::NONE)
                        .password(!self.login_show_password)
                        // Приглушённая подсказка (#2443), иначе hint совпадает с
                        // введённым текстом по цвету и читается как значение.
                        .hint_text(egui::RichText::new("Пароль").color(theme::TEXT_DIM))
                        .desired_width((w - 36.0).max(40.0));
                    let resp = ui.add(edit).labelled_by(lab.id);
                    if crate::icons::eye_button(ui, self.login_show_password) {
                        self.login_show_password = !self.login_show_password;
                    }
                    resp
                })
                .inner
            })
            .inner;
        let enter = resp.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter));
        if let Some(err) = &self.login_error {
            ui.add_space(12.0);
            // Алерт-бокс во всю ширину формы (L2 #2508-ревью).
            let alert_w = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(alert_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::new()
                        // Заливка плотнее (#2598): прежние 20/110
                        // читались прозрачным пятном на форме.
                        .fill(theme::alpha(theme::ERROR, 64))
                        .stroke(egui::Stroke::new(1.0, theme::alpha(theme::ERROR, 190)))
                        .corner_radius(egui::CornerRadius::same(3))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                crate::icons::error_circle_icon(ui, 16.0, theme::ERROR);
                                ui.label(RichText::new(err.clone()).color(theme::ERROR));
                            });
                        });
                },
            );
        }
        ui.add_space(12.0);
        let can = !self.login_password.is_empty() && !self.login_pending;
        let (text, name) = if self.login_pending {
            ("Вход…", "Войти")
        } else if self.login_error.is_some() {
            ("Повторить вход →", "Повторить вход")
        } else {
            ("Войти →", "Войти")
        };
        // Полная ширина формы; доступное имя без стрелки — шаги
        // кликают по «Войти». Кнопка всегда мятная эталона (#2531 S3):
        // пустоту пароля гейтит клик, не серая заливка.
        let form_w = ui.available_width();
        let clicked =
            widgets::primary_button_enabled_wide(ui, text, true, Some(name), false, form_w);
        if (clicked && can) || (enter && can) {
            self.submit_login();
        }
        // Публичная документация гостю (#2446): тихая ссылка под формой.
        ui.add_space(8.0);
        if widgets::text_button(ui, RichText::new("Документация").color(theme::MINT)) {
            self.open_public_docs();
        }
    }

    fn submit_login(&mut self) {
        if self.login_password.is_empty() || self.login_pending {
            return;
        }
        self.login_pending = true;
        self.login_error = None;
        let password = self.login_password.clone();
        self.api.spawn_login(self.tx(), password);
    }

    /// Пришёл список проектов (#2416): Loaded, проект по умолчанию;
    /// доска грузится при открытии проекта, не фоном под списком.
    pub(crate) fn on_projects_list(&mut self, list: Vec<crate::api::ProjectRow>) {
        self.projects_in_flight = false;
        self.poll_in_flight = false;
        self.projects = list;
        self.projects_load = ProjectsLoad::Loaded;
        self.ensure_default_project();
        if self.screen == Screen::Workspace {
            self.refresh_board();
        }
    }

    /// Ответ экрана входа (#2416): успех уводит в список проектов
    /// с перечитыванием, ошибка остаётся текстом под формой.
    pub(crate) fn on_login_result(&mut self, result: Result<(), String>) {
        self.login_pending = false;
        match result {
            Ok(()) => {
                self.login_error = None;
                self.login_password.clear();
                self.screen = Screen::Projects;
                self.projects_load = ProjectsLoad::Loading;
                self.refresh_projects();
            }
            Err(e) => {
                self.login_error = Some(e);
                self.screen = Screen::Login;
            }
        }
    }

    /// Выход выполнен (#2416): экран логина, поля и полётные флаги
    /// очищены, следующий вход перечитает список с Loading.
    pub(crate) fn on_logged_out(&mut self) {
        self.screen = Screen::Login;
        self.login_pending = false;
        self.login_error = None;
        self.login_password.clear();
        self.login_show_password = false;
        self.save_pending = None;
        self.poll_in_flight = false;
        self.projects_in_flight = false;
        self.devices_in_flight = false;
        self.awaiting_comment = false;
        self.comment_text.clear();
        self.reply_to = None;
        self.card = None;
        self.project_selector_open = false;
        self.projects_load = ProjectsLoad::Loading;
        self.devices_load = super::app::DevicesLoad::Loading;
        self.device_modal.open = false;
        self.device_modal.error = None;
        self.device_disconnect.open = false;
        self.device_disconnect.error = None;
        self.registered_secret = None;
        self.delete_confirm = None;
        self.connection_modal.open = false;
        self.connection_error = None;
        self.connections_load = super::app::ConnectionsLoad::Loading;
    }

    /// Ошибка Done(Err) (#2416): Some(ошибка) — не обработана здесь,
    /// вызывающий решает про автоопрос/статус-строку; None — поглощена.
    /// Центральный 401-контур (C2) поглощает всё, кроме экрана Login.
    /// Ошибка списка поглощается только на экране Projects: инвариант —
    /// там в полёте только само чтение списка (доска/мутации живут в
    /// Workspace), поэтому чужие флаги по одному bool не сбрасываются
    /// (ревью #2416, Low про гонку флагов).
    pub(crate) fn on_done_error(&mut self, e: String) -> Option<String> {
        use super::app::SaveKind;
        // Гостевой экран (#2446): центральный контур ошибку не ведёт
        // на вход — публичные запросы идут своими каналами Msg.
        if self.screen == Screen::PublicDocs {
            return None;
        }
        if e.starts_with("HTTP 401") && self.screen != Screen::Login {
            self.enter_login_on_401();
            return None;
        }
        let pending = self.save_pending;
        self.awaiting_comment = false;
        // Ошибка контура подключений (#2375): модалка остаётся
        // открытой с вводом целым, текст ошибки живёт в ней.
        if matches!(
            self.save_pending,
            Some(SaveKind::Connection) | Some(SaveKind::ConnectionDelete)
        ) || (self.save_pending == Some(SaveKind::ConnectionPatch) && self.connection_modal.open)
        {
            self.save_pending = None;
            self.connection_error = Some(crate::api::connection_error_text(&e));
            return None;
        }
        self.save_pending = None;
        // Мутации устройств (#2415): ошибка поглощается в поле текста
        // внутри окна (status_line на глобальном экране нет): окно
        // остаётся открыто с вводом целым, видна причина отказа.
        match pending {
            Some(SaveKind::Device) => {
                self.device_modal.error = Some(crate::api::device_mutation_error_text(&e));
            }
            Some(SaveKind::SpawnSettings) => {
                self.spawn_settings_modal.error = Some(crate::api::device_mutation_error_text(&e));
            }
            Some(SaveKind::DeviceDisconnect) => {
                self.device_disconnect.error = Some(crate::api::device_mutation_error_text(&e));
            }
            // Мутации секретов (#2507): ошибка — текстом внутри окна.
            Some(SaveKind::Secret) | Some(SaveKind::SecretDelete) => {
                if let Some(kind) = pending {
                    self.on_secret_done_error(kind, &e);
                }
            }
            _ => {}
        }
        if matches!(
            pending,
            Some(SaveKind::Device)
                | Some(SaveKind::SpawnSettings)
                | Some(SaveKind::DeviceDisconnect)
                | Some(SaveKind::Secret)
                | Some(SaveKind::SecretDelete)
        ) {
            return None;
        }
        if self.screen == Screen::Projects && self.projects_in_flight {
            self.projects_in_flight = false;
            self.poll_in_flight = false;
            self.projects_load = ProjectsLoad::Failed(e);
            return None;
        }
        // Ошибки чтения списка устройств идут отдельным каналом
        // Msg::DevicesFailed (#2415 раунд ревью): сюда не попадают
        // и save_pending мутаций не трогают.
        Some(e)
    }

    /// Успешная мутация (#2368/#2416): модалка сохранения закрывается
    /// только по успеху, все списки перечитываются. Вынесено из poll
    /// в app_screens, чтобы вернуть poll под порог сложности qlty.
    pub(crate) fn on_done_ok(&mut self) {
        use super::app::SaveKind;
        self.status_line = "Готово".into();
        if self.awaiting_comment {
            self.comment_text.clear();
            self.comment_attach.clear();
            self.reply_to = None;
            self.awaiting_comment = false;
        }
        let kind = self.save_pending.take();
        match kind {
            Some(SaveKind::NewTask) => {
                self.new_task.open = false;
                self.new_task.attach_statement.clear();
                self.new_task.attach_result.clear();
            }
            Some(SaveKind::Goal) => {
                self.goal_modal.open = false;
                self.goal_modal.attach.clear();
            }
            Some(SaveKind::Cron) => {
                self.cron_modal.open = false;
                self.cron_modal.attach.clear();
            }
            Some(SaveKind::Reason) => {
                if self.reason_modal.action == "delete" {
                    self.card = None;
                }
                self.reason_modal.open = false;
                self.reason_modal.attach.clear();
            }
            // Подключение/редактирование и отключение (#2415):
            // окно закрывается только по Done(Ok) — сюда попадаем
            // только с успехом; список устройств перечитывается
            // ниже по варианту вида.
            Some(SaveKind::Device) => {
                self.device_modal.open = false;
                self.device_modal.error = None;
            }
            Some(SaveKind::SpawnSettings) => {
                self.spawn_settings_modal.open = false;
                self.spawn_settings_modal.error = None;
            }
            Some(SaveKind::DeviceDisconnect) => {
                self.device_disconnect.open = false;
                self.device_disconnect.error = None;
            }
            // Регистрация подключения завершается Msg::Registered,
            // а не Done: ветка страхует от закрытого совпадения.
            Some(SaveKind::Connection) => {}
            Some(SaveKind::ConnectionDelete) => {
                self.delete_confirm = None;
                self.connection_error = None;
                self.refresh_connections();
            }
            // PATCH паузы/имени (#2531 S5): модалка правки закрывается,
            // список перечитывается (пауза видна сразу).
            Some(SaveKind::ConnectionPatch) => {
                self.connection_modal.open = false;
                self.connection_modal.editing_id = None;
                self.connection_error = None;
                self.refresh_connections();
            }
            // Сохранение секрета (#2507): окно закрывается, показ этого
            // ключа сбрасывается — новое значение видно новым reveal.
            Some(SaveKind::Secret) => {
                let name = self.secret_modal.name.trim().to_string();
                self.revealed.remove(&name);
                self.secret_modal.open = false;
                self.secret_modal.error = None;
                self.secret_modal.value.clear();
                self.secret_modal.show_value = false;
                self.refresh_secrets();
            }
            Some(SaveKind::SecretDelete) => {
                if let Some(k) = self.secret_delete.take() {
                    self.revealed.remove(&k);
                }
                self.secret_delete_error = None;
                self.refresh_secrets();
            }
            None => {}
        }
        self.refresh_board();
        self.refresh_goals();
        self.refresh_crons();
        // Перечитывание списка устройств — только после своей
        // успешной мутации (точка из плана #2415).
        if matches!(
            kind,
            Some(SaveKind::Device) | Some(SaveKind::DeviceDisconnect)
        ) {
            self.refresh_devices();
        }
        if let Some(card) = &self.card {
            let n = card.number;
            self.api.spawn_card(self.tx(), n);
        }
    }

    /// Шапка глобальных экранов (#2416, #2415, #2414, #2476): ◈ uwuwu,
    /// пункты «Проекты»/«Устройства»/«Опыт»/«OAuth клиенты» с активным
    /// по текущему экрану, «Выйти» справа. Геометрия эталона (#2598):
    /// h-12 (48), поля px-4/sm:px-6, пункты обречены на узкой ширине
    /// в две строки (#2414) — там высота плавает, не 48.
    pub(crate) fn projects_top_bar(&mut self, ui: &mut egui::Ui, current: Screen) {
        let narrow = ui.available_width() < 620.0;
        egui::Panel::top("projects_top")
            .frame(
                egui::Frame::new()
                    // Непрозрачная заливка (#2598, слово владельца):
                    // альфа 217 поверх того же тёмного фона читалась
                    // как прозрачная шапка; backdrop-blur эталона в
                    // egui нет — непрозрачный токен ближайший аналог.
                    .fill(theme::SURFACE_LOW)
                    .inner_margin(egui::Margin::symmetric(
                        if narrow { 16 } else { 24 },
                        if narrow { 10 } else { 11 },
                    )),
            )
            .show(ui, |ui| {
                // Линия низа — на ГРАНИЦЕ панели (border-b эталона,
                // #2598): max_rect окна контента заканчивается на
                // нижнем поле фрейма, прежняя линия висела на 10px
                // выше края панели полосой того же фона.
                let margin_y: f32 = if narrow { 10.0 } else { 11.0 };
                let bottom = ui.max_rect().bottom() + margin_y - 0.5;
                ui.painter().line_segment(
                    [
                        egui::pos2(ui.max_rect().left(), bottom),
                        egui::pos2(ui.max_rect().right(), bottom),
                    ],
                    egui::Stroke::new(1.0, theme::BORDER),
                );
                // Узкая ширина (#2414, пин wiki_header_overflow): четыре
                // пункта навигации не влезают в один ряд с логотипом и
                // «Выйти» — шапка уходит в две строки, пункты оборачиваются.
                if ui.available_width() < 620.0 {
                    // Мобильная шапка (S2 #2508): первая строка — логотип
                    // и компактный выход иконкой справа, навигация —
                    // целиком второй строкой.
                    ui.horizontal(|ui| {
                        self.top_bar_logo(ui);
                        self.top_bar_status(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.top_bar_exit(ui, true);
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        self.top_bar_nav(ui, current);
                    });
                    return;
                }
                // Десктопная строка фиксированной высоты 26 (48 − поля
                // 11×2 эталона, #2598): аллокация высотой 0 ставила
                // логотип, пункты и «Выйти» лесенкой (урок tabs_row_spread).
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(row_w, 26.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        self.top_bar_logo(ui);
                        // Зазор логотип→навигация эталона: 24 = add_space
                        // 16 + штатный item_spacing 8.
                        ui.add_space(16.0);
                        self.top_bar_nav(ui, current);
                        self.top_bar_status(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.top_bar_exit(ui, false);
                        });
                    },
                );
            });
    }

    fn top_bar_logo(&self, ui: &mut egui::Ui) {
        // Ромб — контурная иконка пейтером (#2531 Low 1): текстовый
        // глиф ◈ фолбэком шрифта рисуется залитым. Геометрия эталона
        // (#2598): зазор ромб→подпись 8, подпись mono 13 medium;
        // strong() в egui вес не меняет, а только цвет, — убран.
        crate::icons::diamond_icon(ui, 13.0, theme::MINT);
        ui.add_space(8.0);
        ui.label(
            RichText::new("uwuwu")
                .monospace()
                .size(13.0)
                .color(theme::MINT),
        );
    }

    /// Глобальная навигация: Проекты, Устройства, Опыт, OAuth клиенты —
    /// экраны вне workspace; клик активного пункта ничего не делает.
    fn top_bar_nav(&mut self, ui: &mut egui::Ui, current: Screen) {
        // Поля и зазоры эталона (#2598): px-2.5 py-1 (10×4), gap-1 (4);
        // глобальные поля кнопок темы (10×7) плашку растягивали.
        ui.scope(|ui| {
            let st = ui.style_mut();
            st.spacing.button_padding = egui::vec2(10.0, 4.0);
            st.spacing.item_spacing.x = 4.0;
            // interact_size.y темы (34) — пол высоты кнопки в egui;
            // без этого порога плашка не ужимается до 26 ни min_size.
            st.spacing.interact_size.y = 26.0;
            self.top_bar_nav_items(ui, current);
        });
    }

    fn top_bar_nav_items(&mut self, ui: &mut egui::Ui, current: Screen) {
        let nav = |ui: &mut egui::Ui, text: &str, active: bool| {
            // Активная плашка эталона (#2598): surface-container-highest
            // с рамкой outline-variant; прежде — заливка пониже тоном
            // без рамки (SURFACE_HIGH), плашка сливалась с шапкой.
            let (fill, fg, stroke) = if active {
                (
                    theme::SURFACE_HIGHEST,
                    theme::TEXT,
                    egui::Stroke::new(1.0, theme::BORDER),
                )
            } else {
                (
                    egui::Color32::TRANSPARENT,
                    theme::TEXT_DIM,
                    egui::Stroke::NONE,
                )
            };
            let btn = egui::Button::new(RichText::new(text).size(12.0).color(fg))
                .fill(fill)
                .stroke(stroke)
                // Высота плашки эталона 26: без min_size кнопки
                // упирались в глобальный interact_size.y темы (34)
                // и шапка была 56 вместо h-12 эталона (#2598).
                .min_size(egui::vec2(0.0, 26.0))
                .corner_radius(egui::CornerRadius::same(4));
            // «Опыт» навигации отличается от заголовка страницы «Опыт»
            // префиксом: дереву доступности нужны разные имена (S9 #2508).
            let resp = ui.add(btn);
            let resp = if text == "Опыт" {
                resp.accessible_name("Навигация: Опыт")
            } else {
                resp
            };
            resp.clicked()
        };
        if nav(ui, "Проекты", current == Screen::Projects) && current != Screen::Projects {
            self.screen = Screen::Projects;
            self.projects_load = ProjectsLoad::Loading;
            self.refresh_projects();
        }
        if nav(ui, "Устройства", current == Screen::Devices) && current != Screen::Devices
        {
            self.open_devices();
        }
        // Порядок макета (S2 #2508): Опыт раньше OAuth-клиентов.
        if nav(ui, "Опыт", current == Screen::Experience) && current != Screen::Experience {
            self.screen = Screen::Experience;
        }
        if nav(ui, "OAuth клиенты", current == Screen::Connections)
            && current != Screen::Connections
        {
            self.open_connections();
        }
    }

    /// Статус-строка на глобальных экранах (#2414 ревью High-1):
    /// предупреждения вики не должны молчать вне workspace.
    fn top_bar_status(&self, ui: &mut egui::Ui) {
        // Ошибки рисует полноширинный баннер под топбаром (S2 #2508),
        // здесь живут только предупреждения и «Готово».
        if self.status_line.is_empty() || self.status_line.starts_with("Ошибка") {
            return;
        }
        ui.label(RichText::new(&self.status_line).color(theme::TEXT_DIM));
    }

    fn top_bar_exit(&mut self, ui: &mut egui::Ui, compact: bool) {
        if crate::icons::logout_button(ui, compact) {
            self.api.spawn_logout(self.tx());
        }
    }

    /// Полноширинный баннер ошибки под топбаром (S2 #2508): фон
    /// error/10, иконка «(!)», «Повторить» перечитывает текущий
    /// экран, крестик прячет этот текст до следующей ошибки.
    /// Содержимое экрана под баннером не стирается.
    /// Текущая load-ошибка экрана (C3 #2508): баннер S2 покрывает и
    /// ошибки чтения списков, а не только мутационные (status_line).
    /// Возвращает человеческий текст; повтор — `retry_current`.
    fn load_error_text(&self) -> Option<String> {
        use super::app::{ConnectionsLoad, DevicesLoad, Tab};
        use crate::wiki::{WikiCtx, WikiLoad};
        let wiki_failed = |ctx: WikiCtx| match &self.wiki_state(ctx).load {
            WikiLoad::Failed(e) => Some(crate::api::wiki_error_text(e)),
            _ => None,
        };
        match self.screen {
            Screen::Projects => match &self.projects_load {
                ProjectsLoad::Failed(e) => Some(crate::api::projects_error_text(e)),
                _ => None,
            },
            Screen::Devices => match &self.devices_load {
                DevicesLoad::Failed(e) => Some(crate::api::devices_error_text(e)),
                _ => None,
            },
            Screen::Connections => match &self.connections_load {
                ConnectionsLoad::Failed(e) => Some(e.clone()),
                _ => None,
            },
            Screen::Experience => wiki_failed(WikiCtx::Experience),
            // Гость (#2446): ошибка списка рисуется локально экраном.
            Screen::PublicDocs => None,
            Screen::Workspace => {
                if self.tab == Tab::Docs {
                    wiki_failed(WikiCtx::Docs)
                } else if self.tab == Tab::Secrets {
                    match &self.secrets_load {
                        super::app::SecretsLoad::Failed(e) => {
                            Some(crate::api::secrets_error_text(e))
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            }
            Screen::Login => None,
        }
    }

    pub(crate) fn error_banner(&mut self, ui: &mut egui::Ui) {
        // Мутационная ошибка (status_line) приоритетнее load-ошибки.
        let text = if self.status_line.starts_with("Ошибка") {
            self.status_line.clone()
        } else {
            match self.load_error_text() {
                Some(t) => t,
                None => return,
            }
        };
        if self.error_banner_dismissed == text {
            return;
        }
        let mut retry = false;
        let mut dismiss = false;
        egui::Panel::top("error_banner")
            .frame(
                egui::Frame::new()
                    // Заливка плотнее (#2598): прежние 26/120 на
                    // всю ширину читались прозрачной полосой.
                    .fill(theme::alpha(theme::ERROR, 64))
                    .stroke(egui::Stroke::new(1.0, theme::alpha(theme::ERROR, 190)))
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("(!)").strong().color(theme::ERROR));
                    ui.label(RichText::new(text.clone()).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("×").clicked() {
                            dismiss = true;
                        }
                        ui.add_space(8.0);
                        if widgets::text_button(ui, RichText::new("Повторить").color(theme::TEXT))
                        {
                            retry = true;
                        }
                    });
                });
            });
        if dismiss {
            self.error_banner_dismissed = text.clone();
        }
        if retry {
            // Повтор сбрасывает отклонение (C1 раунд 2): повторное
            // падение тем же текстом обязано снова показать баннер,
            // иначе экран остаётся пустым без ошибки и без повтора.
            self.error_banner_dismissed = String::new();
            self.retry_current();
        }
    }

    /// Перечитать текущий экран (кнопка «Повторить» баннера S2).
    fn retry_current(&mut self) {
        use super::app::Tab;
        match self.screen {
            Screen::Projects => {
                self.projects_load = ProjectsLoad::Loading;
                self.refresh_projects();
            }
            Screen::Devices => {
                self.devices_load = super::app::DevicesLoad::Loading;
                self.refresh_devices();
            }
            Screen::Connections => self.refresh_connections(),
            Screen::Experience => self.ensure_wiki_loaded(crate::wiki::WikiCtx::Experience, true),
            Screen::PublicDocs => self.ensure_public_loaded(true),
            Screen::Login => {}
            Screen::Workspace => match self.tab {
                Tab::Board => self.refresh_board(),
                Tab::Goals => self.refresh_goals(),
                Tab::Schedule => self.refresh_crons(),
                Tab::Docs => self.ensure_wiki_loaded(crate::wiki::WikiCtx::Docs, true),
                Tab::Secrets => self.load_secrets(),
            },
        }
    }

    /// Общий список проектов (#2416): заголовок со счётчиком, сетка
    /// карточек в ScrollArea; состояния Loading/Failed/пусто — по C3.
    pub(crate) fn projects_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                ScrollArea::vertical()
                    .id_salt("projects_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Контейнер max-w-5xl эталона; мобильные поля
                        // px-4 (#2531 S2) — заголовок не липнет к краю.
                        let avail = ui.available_width();
                        let w = if avail < 620.0 {
                            (avail - 32.0).max(160.0)
                        } else {
                            avail.min(1024.0)
                        };
                        let side = ((ui.available_width() - w) / 2.0).max(0.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(w);
                                self.projects_body(ui);
                            });
                        });
                    });
            });
    }

    fn projects_body(&mut self, ui: &mut egui::Ui) {
        // Привязка к верху (S4 #2508): вертикального центрирования нет.
        ui.add_space(20.0);
        match &self.projects_load {
            ProjectsLoad::Loading => {
                ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            }
            // Load-ошибка — баннер под топбаром (C3 #2508), не инлайн-текст.
            ProjectsLoad::Failed(_) => {}
            ProjectsLoad::Loaded => {
                let n = self.projects.len();
                // Заголовок макета: название + серый счётчик plain-текстом.
                // (#2598) Строка фиксированной высоты заголовка: счётчик
                // центрируется по высоте «Проекты», а не липнет к верху
                // строки (визуальный центр глитч-подписи и счётчика
                // расходился на глаз владельца).
                let title_h = ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        "Проекты".to_string(),
                        egui::FontId::new(
                            22.0,
                            egui::FontFamily::Name(theme::HEADING_FAMILY.into()),
                        ),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .y
                });
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(row_w, title_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        widgets::glitch_title(ui, "Проекты", 22.0, theme::TEXT);
                        // Счётчик пустого состояния — тег в рамке (#2531 S3).
                        if n == 0 {
                            widgets::count_chip(
                                ui,
                                &widgets::plural(n, "проект", "проекта", "проектов"),
                                theme::TEXT_DIM,
                            );
                        } else {
                            ui.label(
                                RichText::new(widgets::plural(n, "проект", "проекта", "проектов"))
                                    .color(theme::TEXT_DIM),
                            );
                        }
                    },
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(14.0);
                if n == 0 {
                    self.projects_empty(ui);
                } else {
                    self.projects_list(ui);
                }
            }
        }
    }

    /// Пустое состояние (#2416): без кнопки создания — модалка и
    /// реестр проектов — объём #2424. Высокая карточка эталона
    /// projects_empty (#2551 S5): поля по вертикали центрируют блок.
    fn projects_empty(&self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(24, 72))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(
                        rect,
                        egui::CornerRadius::same(4),
                        theme::SURFACE_HIGH,
                    );
                    painter.rect_stroke(
                        rect,
                        egui::CornerRadius::same(4),
                        egui::Stroke::new(1.0, crate::theme::BORDER),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "◈",
                        egui::FontId::monospace(20.0),
                        crate::theme::MINT,
                    );
                    ui.add_space(12.0);
                    ui.label(crate::theme::heading(
                        "Нет активных проектов",
                        16.0,
                        crate::theme::TEXT,
                    ));
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Проекты задаются в конфиге сервера: файл из UWUWU_SERVER_CONFIG, секции [[project]]",
                        )
                        .color(crate::theme::TEXT_DIM),
                    );
                });
            });
    }

    /// Список проектов одной колонкой (S4 #2508): карточка с именем,
    /// устройством моно-подписью слева и метриками из DTO справа.
    fn projects_list(&mut self, ui: &mut egui::Ui) {
        let projects = self.projects.clone();
        let mut opened: Option<String> = None;
        for p in &projects {
            if project_card(ui, p) {
                opened = Some(p.name.clone());
            }
            ui.add_space(12.0);
        }
        if let Some(name) = opened {
            self.open_project(name);
        }
    }
}

/// Карточка проекта: клик по всей площади открывает проект.
/// Метрики — одной горизонтальной строкой перед стрелкой
/// (#2531 S3): «N требуют внимания» красным, «N в работе» и имя
/// устройства голубым #7eb6f7, остальные приглушённо; на мобильном
/// строка метрик — под описанием слева.
fn project_card(ui: &mut egui::Ui, p: &crate::api::ProjectRow) -> bool {
    // Метрики — данные (текст+цвет) отдельно от раскладки (#2598):
    // высота строки метрик меряется по шрифту ДО рендера, чтобы блок
    // метрик и стрелка центрировались против контента карточки, а не
    // прижимались к её низу аллокацией высотой 0 (стрелка при этом
    // уезжала выше текста: у неё был дефолтный кегль, у метрик — 12).
    fn metric_items(
        p: &crate::api::ProjectRow,
        dot_before_time: bool,
    ) -> Vec<(String, egui::Color32)> {
        let mut v: Vec<(String, egui::Color32)> = Vec::new();
        if p.needs_attention_count > 0 {
            v.push((
                widgets::plural(
                    p.needs_attention_count.max(0) as usize,
                    "требует внимания",
                    "требуют внимания",
                    "требуют внимания",
                ),
                theme::ERROR,
            ));
        }
        v.push((format!("{} в работе", p.in_work_count), theme::SKY));
        v.push((
            widgets::plural(p.total_count.max(0) as usize, "задача", "задачи", "задач"),
            theme::TEXT_DIM,
        ));
        if let Some(rel) = p
            .last_activity_ms
            .and_then(|ms| crate::api::relative_ru(ms, crate::api::now_ms()))
        {
            // Точка-разделитель перед временем мобильной строки
            // эталона (#2551 S5); на десктопе точка не рисуется.
            if dot_before_time {
                v.push(("·".to_string(), theme::TEXT_DIM));
            }
            v.push((rel, theme::TEXT_DIM));
        }
        v
    }
    fn metric_labels(ui: &mut egui::Ui, items: &[(String, egui::Color32)]) {
        for (text, color) in items {
            ui.label(RichText::new(text.as_str()).size(12.0).color(*color));
        }
    }
    // Замер строки метрик кеглем 12: ширины подписей и высота линии.
    let measure = |ui: &egui::Ui, items: &[(String, egui::Color32)]| {
        let sizes = ui.ctx().fonts_mut(|f| {
            items
                .iter()
                .map(|(t, _)| {
                    f.layout_no_wrap(
                        t.clone(),
                        egui::FontId::proportional(12.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                })
                .collect::<Vec<_>>()
        });
        let line_h = sizes.iter().map(|s| s.y).fold(0.0_f32, f32::max);
        (sizes, line_h)
    };
    // Высота wrapped-блока метрик в ширине `width` (жадная симуляция
    // переноса подписей с шагом 12 — как рендерит horizontal_wrapped).
    let wrapped_h = |sizes: &[egui::Vec2], line_h: f32, width: f32| {
        let (mut lines, mut line_w) = (1.0_f32, 0.0_f32);
        for s in sizes {
            let need = if line_w <= 0.0 {
                s.x
            } else {
                line_w + 12.0 + s.x
            };
            if need > width && line_w > 0.0 {
                lines += 1.0;
                line_w = s.x;
            } else {
                line_w = need;
            }
        }
        lines * line_h
    };
    // Высота шапки карточки (имя 16 / глиф / иконка устройства 16)
    // и описания кеглем Body в заданной ширине — для центровки (#2598).
    let body_font = egui::TextStyle::Body.resolve(ui.style());
    let header_h = ui.ctx().fonts_mut(|f| {
        let name_h = f
            .layout_no_wrap(
                p.name.clone(),
                egui::FontId::new(16.0, egui::FontFamily::Name(theme::HEADING_FAMILY.into())),
                egui::Color32::WHITE,
            )
            .size()
            .y;
        let glyph_h = f
            .layout_no_wrap(
                "◈".to_string(),
                egui::FontId::new(body_font.size, egui::FontFamily::Monospace),
                egui::Color32::WHITE,
            )
            .size()
            .y;
        name_h.max(glyph_h).max(16.0)
    });
    let desc_h = |ui: &egui::Ui, width: f32| {
        if p.description.is_empty() {
            0.0
        } else {
            ui.ctx().fonts_mut(|f| {
                f.layout(
                    p.description.clone(),
                    body_font.clone(),
                    egui::Color32::WHITE,
                    width,
                )
                .size()
                .y
            })
        }
    };
    let arrow = |ui: &mut egui::Ui| {
        ui.label(RichText::new("→").size(12.0).color(theme::TEXT_DIM));
    };
    let narrow = ui.available_width() < 620.0;
    let inner = egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::same(16))
        .corner_radius(egui::CornerRadius::same(4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let header = |ui: &mut egui::Ui| {
                ui.label(RichText::new("◈").monospace().color(theme::MINT));
                ui.label(theme::heading(&p.name, 16.0, theme::TEXT));
                if let Some(device) = &p.device {
                    crate::icons::monitor_icon(ui, 16.0);
                    ui.label(
                        RichText::new(device.clone())
                            .monospace()
                            .size(12.0)
                            .color(theme::SKY),
                    );
                }
            };
            // Шапка строки карточки — аллокация фиксированной высоты
            // с центрированием по вертикали (#2598): ромб, имя,
            // иконка устройства и подпись стоят по одному центру.
            let header_row = |ui: &mut egui::Ui, width: f32| {
                ui.allocate_ui_with_layout(
                    egui::vec2(width, header_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| header(ui),
                );
            };
            if narrow {
                // Мобилка эталона (#2551 S5): стрелка — на строке
                // метрик справа, над метриками разделитель. (#2598)
                // Нижняя строка — фиксированная высота блока метрик:
                // стрелка центрируется против метрик, а не ставит
                // свой дефолтный кегль выше них.
                let total_w = ui.available_width();
                header_row(ui, total_w);
                if !p.description.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&p.description).color(theme::TEXT_DIM));
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);
                let items = metric_items(p, true);
                let (sizes, line_h) = measure(ui, &items);
                let arrow_w = ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        "→".to_string(),
                        egui::FontId::proportional(12.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
                });
                // Стрелка — последним элементом ТОЙ Ж wrapped-строки
                // метрик (#2598): egui выравнивает подписи строки по
                // базовой линии, а отдельная ячейка стрелки ставила
                // её выше текста (fallback-шрифт «→» иной метрики) —
                // доказано снимком projects-mobile.
                let mut all_sizes = sizes.clone();
                all_sizes.push(egui::vec2(arrow_w, line_h));
                let row_h = wrapped_h(&all_sizes, line_h, total_w);
                ui.allocate_ui_with_layout(
                    egui::vec2(total_w, row_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(12.0, 0.0);
                                metric_labels(ui, &items);
                                arrow(ui);
                            });
                        });
                    },
                );
            } else {
                // Десктоп (#2551 S5, центровка #2598): метрики слева
                // направо от срочных ко времени перед стрелкой —
                // прежний RTL-контейнер зеркалил ряд. Строка карточки
                // — фиксированная высота max(левый блок, линия метрик):
                // метрики со стрелкой стоят по центру против
                // имени+описания (items-center эталона), а не внизу.
                let items = metric_items(p, false);
                let (sizes, line_h) = measure(ui, &items);
                let mw: f32 = sizes.iter().map(|s| s.x).sum::<f32>()
                    + 12.0 * (sizes.len().saturating_sub(1) as f32);
                let arrow_w = ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        "→".to_string(),
                        egui::FontId::proportional(12.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
                });
                let zone_w = mw + 12.0 + arrow_w;
                let total_w = ui.available_width();
                let left_w = (total_w - zone_w - 8.0).max(120.0);
                let left_h = header_h
                    + if p.description.is_empty() {
                        0.0
                    } else {
                        2.0 + desc_h(ui, left_w)
                    };
                let row_h = left_h.max(line_h);
                // Сетка (#2551 S5) держит правую колонку у края
                // (вложенная аллокация левого блока сжималась по
                // контенту — снимок #2598); центровка метрик по высоте
                // строки — отступ половины разницы внутри ячейки
                // фиксированной высоты row_h.
                egui::Grid::new(("project_card", p.name.clone()))
                    .num_columns(2)
                    .spacing([8.0, 0.0])
                    .show(ui, |ui| {
                        ui.scope(|ui| {
                            ui.set_width(left_w);
                            ui.vertical(|ui| {
                                header_row(ui, left_w);
                                if !p.description.is_empty() {
                                    ui.add_space(2.0);
                                    ui.label(RichText::new(&p.description).color(theme::TEXT_DIM));
                                }
                            });
                        });
                        ui.allocate_ui_with_layout(
                            egui::vec2(zone_w, row_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.add_space((row_h - line_h) / 2.0);
                                ui.horizontal(|ui| {
                                    ui.scope(|ui| {
                                        ui.spacing_mut().item_spacing.x = 12.0;
                                        metric_labels(ui, &items);
                                    });
                                    arrow(ui);
                                });
                            },
                        );
                        ui.end_row();
                    });
            }
            false
        });
    widgets::cyber_hover(
        ui,
        inner.response.rect,
        inner.response.id,
        inner.response.hovered(),
    );
    inner.response.interact(egui::Sense::click()).clicked()
}

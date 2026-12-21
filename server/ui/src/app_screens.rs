//! Экраны Login и Projects общего UI (#2416): вход частью приложения
//! (не отдельный HTML) и общий список проектов по макету Stitch.
//! Данные реальные (NFT-1): поле «Логин», счётчик попыток и бейдж
//! «активен» не рендерятся — таких данных у сервера нет (план #2416).

use super::app::{App, Screen};
use crate::button::Btn;
use crate::list_screen::{list_screen, ListHead};
use crate::load::Load;
use crate::page;
use crate::theme;
use crate::widgets;
use egui::RichText;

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
                let wide = total >= crate::page::BP_DESKTOP;
                if wide {
                    let left_w = (total / 3.0).clamp(320.0, 520.0);
                    let h = ui.available_height();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let panel = egui::Frame::new()
                            .fill(theme::SURFACE_LOW)
                            .inner_margin(theme::inset_all(theme::SPACE_32))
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
                        // Масштабы по CSS эталона входа (#2654 S1):
                        // стеклянные без opacity (×~2.45 к базе
                        // доски), гало-диски bg-*/10 (×1.0).
                        crate::backdrop::paint_scaled(&painter, full, 2.45, 1.0);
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
                        // Поля секции эталона px-8 py-8 (#2654 S2).
                        .inner_margin(theme::inset_all(theme::SPACE_32))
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
                    crate::backdrop::paint_scaled(&painter, full, 2.45, 1.0);
                }
            });
    }

    /// Содержимое левой панели входа: бренд, форма, подпись контура.
    fn login_panel(&mut self, ui: &mut egui::Ui, wide: bool) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                // Бренд эталона (#2654 S2): ромб label-sm (10pt) +
                // «uwuwu» label-lg mono medium — без разрядки
                // пробелами и без капса (HTML входа).
                crate::icons::diamond_icon(ui, 10.0, theme::MINT);
                ui.add_space(theme::SPACE_4);
                ui.label(
                    RichText::new("uwuwu")
                        .monospace()
                        .size(theme::TEXT_13)
                        .color(theme::MINT),
                );
            });
            if wide {
                ui.add_space(((ui.available_height() - 320.0) / 2.0).clamp(16.0, 260.0));
            } else {
                ui.add_space(theme::SPACE_28);
            }
            let w = 320.0f32.min(ui.available_width());
            // Форма эталона — max-w-[320px] mx-auto: центрирована в
            // панели (#2654 S2; прежняя левая направляющая #2551
            // давала асимметрию на мобильной ширине).
            let side = ((ui.available_width() - w) / 2.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    widgets::glitch_title(ui, "Вход", theme::TEXT_24, theme::TEXT);
                    ui.add_space(theme::SPACE_16);
                    self.login_form(ui);
                });
            });
            if wide {
                ui.add_space((ui.available_height() - 24.0).max(12.0));
            } else {
                ui.add_space(theme::SPACE_28);
            }
            ui.label(
                RichText::new("UWUWU // КОНТУР УПРАВЛЕНИЯ")
                    .monospace()
                    .size(theme::TEXT_11)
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
        let lab = ui.label(
            RichText::new("ПАРОЛЬ")
                .size(theme::TEXT_11)
                .color(theme::TEXT_DIM),
        );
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
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
            .inner_margin(theme::inset(theme::SPACE_14, theme::SPACE_10))
            .show(ui, |ui| {
                let w = ui.available_width();
                // Контент по центру высоты поля (#2551 S2), не прижат вверх.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::SPACE_2;
                    // interact_size темы (34) растягивал Edit выше
                    // кегля, и плейсхолдер прижимался к верху поля;
                    // высота ряда — по глазу (22), рамку дают поля
                    // фрейма py-2.5 (#2654 S2, прецедент public).
                    ui.style_mut().spacing.interact_size.y = 22.0;
                    let edit = egui::TextEdit::singleline(&mut self.login_password)
                        // #2524: внешний Frame выше — единственная рамка;
                        // собственный фрейм TextEdit давал «парад рамок».
                        .frame(egui::Frame::NONE)
                        // Текст/плейсхолдер эталона — text-body-md (#2654 S2).
                        .font(egui::FontId::proportional(theme::TEXT_14))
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
            ui.add_space(theme::SPACE_12);
            // Алерт-бокс во всю ширину формы (L2 #2508-ревью).
            let alert_w = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(alert_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::new()
                        // Контракт эталона входа (#2654 S2): bg-error/10 +
                        // border-error/40, px-3 py-2.5 — прежние плотные
                        // 64/190 (#2598) расходились с HTML.
                        .fill(theme::alpha(theme::ERROR, 26))
                        .stroke(egui::Stroke::new(1.0, theme::alpha(theme::ERROR, 102)))
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                        .inner_margin(theme::inset(theme::SPACE_12, theme::SPACE_10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = theme::SPACE_8;
                                crate::icons::error_circle_icon(ui, 16.0, theme::ERROR);
                                ui.label(
                                    RichText::new(err.clone())
                                        .size(theme::TEXT_12)
                                        .color(theme::ERROR),
                                );
                            });
                        });
                },
            );
        }
        ui.add_space(theme::SPACE_12);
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
        // Высота эталона py-2.5 (#2654 S2): прежде CONTROL_H 34 —
        // кнопка входа тоньше формы на снимках.
        let clicked = Btn::new(text)
            .name(name)
            .wide(form_w)
            .height(theme::CONTROL_H_LG)
            .show(ui);
        if (clicked && can) || (enter && can) {
            self.submit_login();
        }
        // Ссылки «Документация» под формой в эталоне входа нет
        // (#2654 S2; прежняя ссылка #2446 удалена по HTML).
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
        self.projects = Load::Done(list);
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
                self.projects = Load::Loading;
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
        self.projects = Load::Loading;
        self.devices = Load::Loading;
        self.device_modal.open = false;
        self.device_modal.error = None;
        self.device_disconnect.open = false;
        self.device_disconnect.error = None;
        self.registered_secret = None;
        self.delete_confirm = None;
        self.connection_modal.open = false;
        self.connection_error = None;
        self.connections = Load::Loading;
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
        if pending == Some(SaveKind::CardAction) {
            // Ошибка полёта: текст поля цел, вооружение снято.
            self.pending_card_action = None;
            self.delete_armed = None;
        }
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
            self.projects = Load::Failed(e);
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
            // Карточное действие с причиной (#2937): успех тратит
            // текст поля и вложения; удаление закрывает карточку.
            Some(SaveKind::CardAction) => {
                let (delete, consumes) = self.pending_card_action.take().unwrap_or((false, false));
                if consumes {
                    self.comment_text.clear();
                    self.comment_attach.clear();
                }
                if delete {
                    self.card = None;
                }
                self.delete_armed = None;
                self.reason_hint_for = None;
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
    /// по текущему экрану, «Выйти» справа. Каркас — общий [`page::top_bar`]
    /// (h-12 эталона, поля px-4/sm:px-6, линия низа на краю панели, на
    /// телефоне две строки — 88).
    pub(crate) fn projects_top_bar(&mut self, ui: &mut egui::Ui, current: Screen) {
        let stacked = page::is_mobile(ui.available_width());
        page::top_bar(ui, "projects_top", stacked, |ui| {
            self.global_top_bar_rows(ui, current)
        });
    }

    /// Ряды глобальной шапки.
    fn global_top_bar_rows(&mut self, ui: &mut egui::Ui, current: Screen) {
        // Узкая ширина (#2414, пин wiki_header_overflow): четыре
        // пункта навигации не влезают в один ряд с логотипом и
        // «Выйти» — шапка уходит в две строки, пункты оборачиваются.
        if page::is_mobile(ui.available_width()) {
            // Мобильная шапка (S2 #2508): первая строка — логотип
            // и компактный выход иконкой справа, навигация —
            // целиком второй строкой.
            page::top_bar_row(ui, page::TOP_BAR_ROW_PAD, |ui| {
                ui.horizontal(|ui| {
                    self.top_bar_logo(ui);
                    self.top_bar_status(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.top_bar_exit(ui, true);
                    });
                });
            });
            page::top_bar_row(ui, page::TOP_BAR_NAV_PAD, |ui| {
                ui.horizontal_wrapped(|ui| self.top_bar_nav(ui, current));
            });
            return;
        }
        // Десктопная строка — ряд h-12 общей шапки: логотип, пункты и
        // «Выйти» по центру ряда (аллокация высотой 0 ставила их
        // лесенкой, урок tabs_row_spread).
        ui.horizontal(|ui| {
            self.top_bar_logo(ui);
            // Зазор логотип→навигация эталона: 24 = add_space
            // 16 + штатный item_spacing 8.
            ui.add_space(theme::SPACE_16);
            self.top_bar_nav(ui, current);
            self.top_bar_status(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.top_bar_exit(ui, false);
            });
        });
    }

    fn top_bar_logo(&self, ui: &mut egui::Ui) {
        // Ромб — контурная иконка пейтером (#2531 Low 1): текстовый
        // глиф ◈ фолбэком шрифта рисуется залитым. Геометрия эталона
        // (#2598): зазор ромб→подпись 8, подпись mono 13 medium;
        // strong() в egui вес не меняет, а только цвет, — убран.
        crate::icons::diamond_icon(ui, 10.0, theme::MINT);
        ui.add_space(theme::SPACE_8);
        ui.label(
            RichText::new("uwuwu")
                .monospace()
                .size(theme::TEXT_13)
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
            st.spacing.item_spacing.x = theme::SPACE_4;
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
            let btn = egui::Button::new(RichText::new(text).size(theme::TEXT_12).color(fg))
                .fill(fill)
                .stroke(stroke)
                // Высота плашки эталона 26: без min_size кнопки
                // упирались в глобальный interact_size.y темы (34)
                // и шапка была 56 вместо h-12 эталона (#2598).
                .min_size(egui::vec2(0.0, 26.0))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER));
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
            self.projects = Load::Loading;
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
        use super::app::Tab;
        use crate::wiki::WikiCtx;
        let wiki_failed = |ctx: WikiCtx| {
            self.wiki_state(ctx)
                .slugs
                .error()
                .map(crate::api::wiki_error_text)
        };
        match self.screen {
            Screen::Projects => self.projects.error().map(crate::api::projects_error_text),
            Screen::Devices => self.devices.error().map(crate::api::devices_error_text),
            Screen::Connections => self.connections.error().map(str::to_string),
            Screen::Experience => wiki_failed(WikiCtx::Experience),
            // Гость (#2446): ошибка списка рисуется локально экраном.
            Screen::PublicDocs => None,
            Screen::Workspace => match self.tab {
                Tab::Docs => wiki_failed(WikiCtx::Docs),
                Tab::Secrets => self.secrets.error().map(crate::api::secrets_error_text),
                _ => None,
            },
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
                    // Текст баннера — на направляющей колонки страницы.
                    .inner_margin(theme::inset(
                        page::gutter(ui.available_width()),
                        theme::SPACE_8,
                    )),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("(!)").strong().color(theme::ERROR));
                    ui.label(RichText::new(text.clone()).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("×").clicked() {
                            dismiss = true;
                        }
                        ui.add_space(theme::SPACE_8);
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
                self.projects = Load::Loading;
                self.refresh_projects();
            }
            Screen::Devices => {
                self.devices = Load::Loading;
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

    /// Общий список проектов (#2416): общий каркас страницы — колонка,
    /// скролл у края окна и шапка из `page`; состояния Loading/Failed/
    /// пусто — по C3 (ошибка чтения — баннер под шапкой приложения).
    pub(crate) fn projects_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page::page_scroll(ui, "projects_scroll", |ui| self.projects_body(ui));
            });
    }

    /// Каркас экрана-списка (`list_screen`): рамка страницы не зависит
    /// от состояния чтения; действия в шапке нет (#2424).
    fn projects_body(&mut self, ui: &mut egui::Ui) {
        let projects = self.projects.clone();
        list_screen(
            ui,
            ListHead {
                title: "Проекты",
                glitch: true,
                count: |n| widgets::plural(n, "проект", "проекта", "проектов"),
                chip_zero: true,
                action: None,
                action_always: false,
                inline_action_mobile: false,
                action_mobile_hidden: false,
            },
            &projects,
            |ui, rows| {
                if rows.is_empty() {
                    self.projects_empty(ui);
                } else {
                    self.projects_list(ui, rows);
                }
            },
        );
    }

    /// Пустое состояние (#2416): без кнопки создания — модалка и
    /// реестр проектов — объём #2424. Высокая карточка эталона
    /// projects_empty (#2551 S5): поля по вертикали центрируют блок.
    fn projects_empty(&self, ui: &mut egui::Ui) {
        crate::empty::empty_state(
            ui,
            crate::empty::Empty::new("Нет активных проектов")
                .glyph("◈")
                .subtitle(
                    "Проекты задаются в конфиге сервера: файл из UWUWU_SERVER_CONFIG, секции [[project]]",
                )
                .pad_y(theme::SPACE_24 * 3.0),
        );
    }

    /// Список проектов одной колонкой (S4 #2508): карточка с именем,
    /// устройством моно-подписью слева и метриками из DTO справа.
    fn projects_list(&mut self, ui: &mut egui::Ui, projects: &[crate::api::ProjectRow]) {
        let mut opened: Option<String> = None;
        for p in projects {
            if project_card(ui, p) {
                opened = Some(p.name.clone());
            }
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
            ui.label(
                RichText::new(text.as_str())
                    .monospace()
                    .size(theme::TEXT_11)
                    .color(*color),
            );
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
                        egui::FontId::monospace(theme::TEXT_11),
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
                line_w + 8.0 + s.x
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
                egui::FontId::new(
                    theme::TEXT_18,
                    egui::FontFamily::Name(theme::MEDIUM_FAMILY.into()),
                ),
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
    let arrow = |ui: &mut egui::Ui| {
        ui.label(
            RichText::new("→")
                .size(theme::TEXT_12)
                .color(theme::TEXT_DIM),
        );
    };
    let narrow = crate::page::is_mobile(ui.available_width());
    // Корень карточки — точная аллокация доступной ширины (#2937 S2):
    // без неё рамка внутри тела ставила ширину по доступной внутри
    // себя, и ширина стека нарастала на margin с каждой карточкой
    // (ступенька правого края от карточки к карточке).
    // Ширина колонки — от ширины экрана, не от доступной ширины
    // стека: доступная ширина нарастает на толщину рамки каждой
    // карточкой (ступенька), экранная постоянна для всего списка.
    let screen_w = ui
        .ctx()
        .input(|i| i.raw.screen_rect.map(|r| r.width()))
        .unwrap_or_else(|| ui.available_width());
    let outer_w = crate::page::column_width(screen_w);
    let inner = ui.allocate_ui_with_layout(
        egui::vec2(outer_w, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .inner_margin(theme::inset_all(theme::SPACE_16))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                .show(ui, |ui| {
                    // Ширина тела — от внешней аллокации минус поля
                    // рамки: set_width(available) внутри тела давал
                    // рамке ширину аллокации плюс margin, и стек
                    // нараста́л по карточкам (#2937 S2).
                    ui.set_width((outer_w - theme::SPACE_16 * 2.0).max(0.0));
                    // Ширина текста замером кегля (#2937 S2): имя и устройство
                    // урезаются по ширине шапки, иначе длинный токен распирает
                    // строку за карточку и правый край шагает по длине имени.
                    let text_w = |ui: &egui::Ui, text: &str, font: egui::FontId| {
                        ui.ctx().fonts_mut(|f| {
                            f.layout_no_wrap(text.to_string(), font, egui::Color32::WHITE)
                                .size()
                                .x
                        })
                    };
                    let header = |ui: &mut egui::Ui, width: f32| {
                        let sp = ui.spacing().item_spacing.x;
                        let glyph_w = text_w(ui, "◈", egui::FontId::monospace(theme::TEXT_11));
                        let (name_w, device_w) = match &p.device {
                            Some(device) => {
                                let dev_full =
                                    text_w(ui, device, egui::FontId::monospace(theme::TEXT_11));
                                // glyph + имя + иконка + устройство с зазорами sp;
                                // имени минимум 40px, устройство урезается первым.
                                let fixed = glyph_w + sp * 3.0 + 16.0;
                                let dev_w = dev_full.min((width - fixed - 40.0).max(24.0));
                                ((width - fixed - dev_w).max(40.0), dev_w)
                            }
                            None => ((width - glyph_w - sp).max(40.0), 0.0),
                        };
                        // Усечение по явной ширине: аллокация ровно w, внутри
                        // неё Label.truncate режет по доступной ширине.
                        let trunc_label = |ui: &mut egui::Ui, rich: RichText, w: f32| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(w, 0.0),
                                egui::Layout::left_to_right(egui::Align::Min),
                                |ui| {
                                    ui.add(egui::Label::new(rich).truncate());
                                },
                            );
                        };
                        ui.label(
                            RichText::new("◈")
                                .monospace()
                                .size(theme::TEXT_11)
                                .color(theme::MINT),
                        );
                        trunc_label(
                            ui,
                            theme::medium(&p.name, theme::TEXT_18, theme::TEXT),
                            name_w,
                        );
                        if let Some(device) = &p.device {
                            crate::icons::monitor_icon(ui, 16.0);
                            trunc_label(
                                ui,
                                RichText::new(device.clone())
                                    .monospace()
                                    .size(theme::TEXT_11)
                                    .color(theme::SKY),
                                device_w,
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
                            |ui| header(ui, width),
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
                            ui.add_space(theme::SPACE_4);
                            ui.label(
                                RichText::new(&p.description)
                                    .size(theme::TEXT_12)
                                    .color(theme::TEXT_DIM),
                            );
                        }
                        ui.add_space(theme::SPACE_8);
                        ui.separator();
                        ui.add_space(theme::SPACE_8);
                        let items = metric_items(p, true);
                        let (sizes, line_h) = measure(ui, &items);
                        let arrow_w = ui.ctx().fonts_mut(|f| {
                            f.layout_no_wrap(
                                "→".to_string(),
                                egui::FontId::proportional(theme::TEXT_12),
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
                        // Стрелка у правого края строки метрик (#2654 S7,
                        // justify-between эталона; прежняя — вплотную к
                        // тексту времени в общем wrapped-ряду).
                        let metrics_w = (total_w - arrow_w - theme::SPACE_8).max(80.0);
                        let row_h = wrapped_h(&sizes, line_h, metrics_w);
                        ui.allocate_ui_with_layout(
                            egui::vec2(total_w, row_h),
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(metrics_w, row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.scope(|ui| {
                                                ui.spacing_mut().item_spacing =
                                                    egui::vec2(8.0, 0.0);
                                                metric_labels(ui, &items);
                                            });
                                        });
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    egui::vec2(arrow_w, row_h),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        ui.add_space((row_h - line_h) / 2.0);
                                        arrow(ui);
                                    },
                                );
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
                            + 8.0 * (sizes.len().saturating_sub(1) as f32);
                        let arrow_w = ui.ctx().fonts_mut(|f| {
                            f.layout_no_wrap(
                                "→".to_string(),
                                egui::FontId::proportional(theme::TEXT_12),
                                egui::Color32::WHITE,
                            )
                            .size()
                            .x
                        });
                        // Зазоры горизонтальных рядов между элементами
                        // — часть бюджета ширины: без них ряд шире
                        // total_w на сумму зазоров и карточка
                        // распирает стек (#2937 S2). Зона метрик
                        // включает свои два зазора (scope меток,
                        // add_space, стрелка).
                        let row_sp = ui.spacing().item_spacing.x;
                        let zone_w = mw + 8.0 + arrow_w + 2.0 * row_sp;
                        let total_w = ui.available_width();
                        let left_w = (total_w - zone_w - 8.0 - 3.0 * row_sp).max(120.0);
                        // Сетка (#2551 S5) держит правую колонку у края
                        // (вложенная аллокация левого блока сжималась по
                        // контенту — снимок #2598); центровка метрик по высоте
                        // строки — отступ половины разницы внутри ячейки
                        // фиксированной высоты row_h.
                        // Левый блок рендерится первым — его фактическая
                        // высота центрирует метрики (#2654 S7): прежняя
                        // Grid-мера занижала шапку, метрики уезжали вниз,
                        // а карточка без описания получала пустую полосу.
                        ui.horizontal_top(|ui| {
                            // Левый блок — точная аллокация left_w (#2937 S2):
                            // vertical по контенту уезжал за left_w на длинных
                            // именах, и ряд карточки становился шире колонки.
                            let left_resp = ui.allocate_ui_with_layout(
                                egui::vec2(left_w, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(left_w);
                                    header_row(ui, left_w);
                                    if !p.description.is_empty() {
                                        ui.add_space(theme::SPACE_2);
                                        ui.label(
                                            RichText::new(&p.description)
                                                .size(theme::TEXT_12)
                                                .color(theme::TEXT_DIM),
                                        );
                                    }
                                },
                            );
                            let left_h = left_resp.response.rect.height();
                            // Добивка левого блока до заданной ширины:
                            // vertical сжимается по контенту, метрики обязаны
                            // стоять у правого края карточки (#2654 S7).
                            let used_w = left_resp.response.rect.width();
                            ui.add_space((left_w - used_w).max(0.0));
                            ui.add_space(theme::SPACE_8);
                            ui.allocate_ui_with_layout(
                                egui::vec2(zone_w, left_h),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.add_space((left_h - line_h) / 2.0);
                                    ui.horizontal(|ui| {
                                        ui.scope(|ui| {
                                            ui.spacing_mut().item_spacing.x = theme::SPACE_8;
                                            metric_labels(ui, &items);
                                        });
                                        ui.add_space(theme::SPACE_8);
                                        arrow(ui);
                                    });
                                },
                            );
                        });
                    }
                    false
                })
        },
    );
    let frame_resp = inner.inner.response;
    widgets::cyber_hover(ui, frame_resp.rect, frame_resp.id, frame_resp.hovered());
    frame_resp.interact(egui::Sense::click()).clicked()
}

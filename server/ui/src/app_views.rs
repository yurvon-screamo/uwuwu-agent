//! Цели и расписание (#1531 С7; визуал — макет Stitch, #2370).
//! Модалки живут в `modals` (выделено по объёму в ревью #2370).

use super::app::{App, CronModal, GoalModal};
use crate::api::{CronRow, GoalRow};
use crate::page::{page_header, page_scroll, PageHead};
use crate::theme;
use crate::widgets;
use egui::RichText;

/// Кегль моно-расписания в карточке крона — дробный, по строке эталона
/// (#2531 S3); вне шкалы кеглей.
const CRON_SCHEDULE_SIZE: f32 = 11.5;

enum RowAction {
    None,
    Edit,
    Delete,
}

/// Действия строки списка справа: иконочные кнопки макета
/// (карандаш/корзина пейтером, F1 #2421); доступные имена уникальны
/// по строке (#2371) — тесты кликают по именам, не по глифам.
fn row_icons(ui: &mut egui::Ui, edit_name: &str, del_name: &str) -> RowAction {
    // Единый хелпер порядка (#2531 S2): ✎ слева, |, 🗑 справа;
    // RTL-обёртка только прижимает ряд к правому краю.
    let mut action = RowAction::None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let (edit, delete) = widgets::icon_actions(ui, edit_name, del_name);
        if edit {
            action = RowAction::Edit;
        } else if delete {
            action = RowAction::Delete;
        }
    });
    action
}

fn panel_frame(fill: egui::Color32, stroke: egui::Stroke) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
        .inner_margin(theme::inset_all(theme::SPACE_16))
}
impl App {
    pub(crate) fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "goals-page-scroll", |ui| {
                    let count_text = widgets::plural(self.goals.len(), "цель", "цели", "целей");
                    if page_header(
                        ui,
                        PageHead {
                            title: "Цели",
                            glitch: true,
                            count_text: Some(count_text),
                            action: Some(("+  Новая цель", "＋ Цель")),
                            eyebrow: Some(("◈", "OBJECTIVES // ВЕКТОРЫ РАЗВИТИЯ")),
                        },
                    ) {
                        self.goal_modal = GoalModal {
                            attach: Default::default(),
                            open: true,
                            id: None,
                            title: String::new(),
                            body: String::new(),
                            status: "open".into(),
                        };
                    }
                    self.goals_list(ui);
                });
            });
    }

    /// Список целей внутри страничного скролла (#2397) — вынесено из
    /// view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn goals_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.goals.is_empty() {
                widgets::empty_state(
                    ui,
                    "◎",
                    "Целей пока нет",
                    "Создайте первую цель кнопкой выше.",
                );
            }
            let mut edit: Option<GoalRow> = None;
            let mut del: Option<i64> = None;
            for g in self.goals.clone() {
                match self.goal_row(ui, &g) {
                    RowAction::Edit => edit = Some(g.clone()),
                    RowAction::Delete => del = Some(g.id),
                    RowAction::None => {}
                }
            }
            if let Some(g) = edit {
                self.goal_modal = GoalModal {
                    attach: Default::default(),
                    open: true,
                    id: Some(g.id),
                    title: g.title,
                    body: g.body,
                    status: g.status,
                };
            }
            if let Some(id) = del {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/projects/{}/goals/{id}", self.project),
                    serde_json::json!({}),
                );
            }
        }
    }

    fn goal_row(&mut self, ui: &mut egui::Ui, g: &GoalRow) -> RowAction {
        // Подписи карточки — эталон goals (#2531 S6, сверено с HTML
        // в S0): open=«В работе» (и доменный комментарий usecase),
        // closed=«Достигнута». Статусов «Запланирована»/«На паузе»
        // эталона в бинарном домене нет — поименованное отклонение
        // матрицы S0 (прежняя подпись «Активна» — слово B3 #2425 —
        // эталоном карточки не подтверждена).
        // Иконка ✦/◈ перед статусом — как в эталоне, не точка.
        let (label, closed, glyph_color) = if g.status == "closed" {
            ("Достигнута", true, theme::SUCCESS)
        } else {
            ("В работе", false, theme::MINT)
        };
        let mut action = RowAction::None;
        let frame =
            panel_frame(theme::SURFACE_LOW, egui::Stroke::new(1.0, theme::BORDER)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if closed {
                        crate::icons::diamond_icon(ui, 12.0, glyph_color);
                    } else {
                        crate::icons::spark_icon(ui, 14.0, glyph_color);
                    }
                    ui.label(RichText::new(label).color(glyph_color));
                    action = row_icons(
                        ui,
                        &format!("Редактировать цель: {}", g.title),
                        &format!("Удалить цель: {}", g.title),
                    );
                });
                ui.add_space(theme::SPACE_6);
                widgets::wrap_label(
                    ui,
                    theme::heading(&widgets::soft_breaks(&g.title), theme::TEXT_17, theme::TEXT),
                );
                if !g.body.is_empty() {
                    ui.add_space(theme::SPACE_4);
                    widgets::wrap_label(
                        ui,
                        RichText::new(widgets::soft_breaks(&g.body)).color(theme::TEXT_DIM),
                    );
                }
            });
        widgets::cyber_hover(
            ui,
            frame.response.rect,
            frame.response.id,
            frame.response.hovered(),
        );
        action
    }

    fn cron_row(&mut self, ui: &mut egui::Ui, c: &CronRow) -> RowAction {
        // Карточка эталона schedule (#2531 S6, сверено с HTML):
        // заголовок с ◈ и иконками одной группой (мобильный баг
        // «ромб в одиночестве» снят), затем чип сырого cron +
        // человеческая подпись + «активо» справа, ниже прошлый/
        // следующий. Строки «Агент:» в эталоне нет.
        let mut action = RowAction::None;
        let frame =
            panel_frame(theme::SURFACE_LOW, egui::Stroke::new(1.0, theme::BORDER)).show(ui, |ui| {
                // Иконки у правого края карточки (#2551 S5): Grid с явной
                // шириной ячейки заголовка (прежняя аллокация высотой 0
                // схлопывалась по заголовку, иконки стояли следом за ним).
                let title_w = (ui.available_width() - 72.0).max(90.0);
                egui::Grid::new(("cron_header", c.title.clone()))
                    .num_columns(2)
                    .spacing([8.0, 0.0])
                    .show(ui, |ui| {
                        ui.scope(|ui| {
                            ui.set_width(title_w);
                            ui.horizontal_top(|ui| {
                                ui.label(RichText::new("◈").monospace().color(theme::MINT));
                                widgets::wrap_label(
                                    ui,
                                    theme::heading(
                                        &widgets::soft_breaks(&c.title),
                                        theme::TEXT_15,
                                        theme::TEXT,
                                    ),
                                );
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (edit_clicked, delete_clicked) = widgets::icon_actions(
                                ui,
                                &format!("Редактировать расписание: {}", c.title),
                                &format!("Удалить расписание: {}", c.title),
                            );
                            if edit_clicked {
                                action = RowAction::Edit;
                            } else if delete_clicked {
                                action = RowAction::Delete;
                            }
                        });
                        ui.end_row();
                    });
                ui.add_space(theme::SPACE_8);
                // Вторая строка эталона (#2551-ревью High): бейдж cron,
                // подпись, статус и Прошлый/Следующий одним рядом
                // (на узкой ширине ряд переносится, структура та же).
                ui.horizontal_wrapped(|ui| {
                    egui::Frame::new()
                        .fill(theme::SURFACE_HIGHEST)
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                        .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_1))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&c.schedule)
                                    .monospace()
                                    .size(CRON_SCHEDULE_SIZE)
                                    .color(theme::MINT),
                            );
                        });
                    if !c.schedule_ru.is_empty() {
                        ui.label(
                            RichText::new(format!("({})", c.schedule_ru))
                                .size(theme::TEXT_12)
                                .color(theme::TEXT_DIM),
                        );
                    }
                    if c.active {
                        ui.label(RichText::new("активно").color(theme::MINT));
                    } else {
                        ui.label(RichText::new("неактивно").color(theme::TEXT_DIM));
                    }
                    ui.add_space(theme::SPACE_6);
                    ui.label(RichText::new("Прошлый:").color(theme::TEXT_DIM));
                    ui.label(
                        RichText::new(widgets::fmt_dt_short(c.last_fire_ms))
                            .monospace()
                            .color(theme::TEXT),
                    );
                    ui.add_space(theme::SPACE_10);
                    ui.label(RichText::new("Следующий:").color(theme::TEXT_DIM));
                    ui.label(
                        RichText::new(widgets::fmt_dt_short(c.next_fire_ms))
                            .monospace()
                            .color(theme::TEXT),
                    );
                });
            });
        widgets::cyber_hover(
            ui,
            frame.response.rect,
            frame.response.id,
            frame.response.hovered(),
        );
        action
    }

    pub(crate) fn schedule_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                page_scroll(ui, "crons-page-scroll", |ui| {
                    let count_text = widgets::plural(self.crons.len(), "задача", "задачи", "задач");
                    if page_header(
                        ui,
                        PageHead {
                            title: "Расписание",
                            glitch: true,
                            count_text: Some(count_text),
                            action: Some(("+ Новое расписание", "＋ Расписание")),
                            eyebrow: Some(("⌘", "CRON // ПЛАНИРОВЩИК ЗАДАЧ")),
                        },
                    ) {
                        self.cron_modal = CronModal {
                            attach: Default::default(),
                            open: true,
                            name: String::new(),
                            editing: false,
                            title: String::new(),
                            schedule: String::new(),
                            project: self.project.clone(),
                            agent: "developer".into(),
                            body: String::new(),
                        };
                    }
                    self.crons_list(ui);
                });
            });
    }

    /// Список расписания внутри страничного скролла (#2397) — вынесено
    /// из view по объёму; свой ScrollArea здесь не нужен и не работает.
    fn crons_list(&mut self, ui: &mut egui::Ui) {
        {
            if self.crons.is_empty() {
                widgets::empty_state(
                    ui,
                    "◷",
                    "Расписаний пока нет",
                    "Добавьте расписание кнопкой выше.",
                );
            }
            let mut edit: Option<CronRow> = None;
            let mut del: Option<String> = None;
            for c in self.crons.clone() {
                match self.cron_row(ui, &c) {
                    RowAction::Edit => edit = Some(c.clone()),
                    RowAction::Delete => del = Some(c.name.clone()),
                    RowAction::None => {}
                }
            }
            if let Some(c) = edit {
                self.cron_modal = CronModal {
                    attach: Default::default(),
                    open: true,
                    name: c.name,
                    editing: true,
                    title: c.title,
                    schedule: c.schedule,
                    project: c.project,
                    agent: c.agent.clone().unwrap_or_else(|| "developer".into()),
                    body: c.body,
                };
            }
            if let Some(name) = del {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/crons/{name}"),
                    serde_json::json!({}),
                );
            }
        }
    }
}

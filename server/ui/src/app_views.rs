//! Цели и расписание (#1531 С7; визуал — макет Stitch, #2370).
//! Модалки живут в `modals` (выделено по объёму в ревью #2370).

use super::app::{App, CronModal, GoalModal};
use crate::api::{CronRow, GoalRow};
use crate::theme;
use crate::widgets;
use egui::{RichText, ScrollArea};

enum RowAction {
    None,
    Edit,
    Delete,
}

/// Ширина контентной колонки под экран (#2400, скрин владельца: на
/// широком экране контент был островом 1024px по центру): кап растёт
/// с окном — 1024 на обычных ширинах, ~72% окна на широких, потолок
/// 1150 (D7 #2425, эталон wide), чтобы строки не становились длиннее.
pub(crate) fn content_width(avail: f32) -> f32 {
    let cap = (avail * 0.72).clamp(1024.0, 1150.0);
    avail.min(cap)
}

/// Центрированная колонка страниц «Цели»/«Расписание»/карточки внутри
/// единого страничного скролла (#2397-3, слово владельца: нужен только
/// общий скролл у края окна, а не локальный у колонки макета): сам
/// ScrollArea занимает всю ширину панели, его полоса — у края окна;
/// центрирование делается внутри скролла, ширина — [`content_width`].
pub(crate) fn page_scroll(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    ScrollArea::vertical()
        .id_salt(salt.to_string())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let w = content_width(ui.available_width());
            // Боковые поля макета (#2531 S2): мобильные px-4 (16),
            // планшетные margin-tablet (24) — заголовки не липнут
            // к краям (было px-0 на projects/goals/schedule/docs).
            let avail = ui.available_width();
            let pad: f32 = if avail < 620.0 {
                16.0
            } else if avail < 1024.0 {
                24.0
            } else {
                0.0
            };
            let inner_w = (w - 2.0 * pad).max(120.0);
            let side = (((avail - w) / 2.0).max(0.0) + pad).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    // Зазор между карточками списков макета — 12px (S2 #2508).
                    ui.spacing_mut().item_spacing.y = 12.0;
                    add(ui);
                });
            });
        });
}

/// Шапка страницы списка: заголовок + серый счётчик plain-текстом
/// без синего бокса и eyebrow-ромбов (S2/S8 #2508), первичная кнопка.
struct PageHead<'a> {
    title: &'a str,
    count_text: String,
    button_text: &'a str,
    button_name: &'a str,
    /// Eyebrow мобильной шапки макета (глиф, текст); None — без него.
    eyebrow: Option<(&'a str, &'a str)>,
}

fn page_header(ui: &mut egui::Ui, h: PageHead) -> bool {
    let mut clicked = false;
    // Верхний воздух заголовка страницы эталона (#2551 S2): без него
    // заголовок десктопа лип к топбару.
    ui.add_space(16.0);
    // Мобильный eyebrow эталона (goals/schedule, #2531 S6): только
    // на узкой ширине, десктопные эталоны его не имеют.
    if ui.available_width() < 620.0 {
        if let Some((glyph, text)) = h.eyebrow {
            widgets::eyebrow(ui, glyph, text);
            ui.add_space(6.0);
        }
    }
    // Переносимый ряд (#2420, приём #2393): RTL-блок сам не
    // переносится — когда остаток строки уже кнопки, она наползает
    // на счётчик. Ширина кнопки меряется видимым button_text тем же
    // шрифтом, что рисует primary_button_named (fallback Button у
    // egui::Button), не доступным именем и не стилем Body. Константа
    // 4.0 в need — допуск на рамку кнопки; то же соглашение в
    // card.rs (card_header), здесь сверху добавлен item_spacing.x,
    // потому что кнопку здесь отделяет от счётчика именно он.
    let title_size = if ui.available_width() < 620.0 {
        24.0
    } else {
        26.0
    };
    ui.horizontal_wrapped(|ui| {
        widgets::glitch_title(ui, h.title, title_size, theme::TEXT);
        ui.label(RichText::new(&h.count_text).color(theme::TEXT_DIM));
        let font = egui::TextStyle::Button.resolve(ui.style());
        let text_w = ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(h.button_text.to_string(), font, egui::Color32::WHITE)
                .size()
                .x
        });
        let need = text_w + ui.spacing().button_padding.x * 2.0 + 4.0 + ui.spacing().item_spacing.x;
        // Остаток — от курсора: available_width внутри wrapped
        // ширину строки не даёт (урок #2393).
        let remaining = ui.max_rect().right() - ui.cursor().min.x;
        if remaining >= need {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                clicked = widgets::primary_button_named(ui, h.button_text, h.button_name);
            });
        } else {
            clicked = widgets::primary_button_named(ui, h.button_text, h.button_name);
        }
    });
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);
    clicked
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
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::same(16))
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
                            count_text,
                            button_text: "+  Новая цель",
                            button_name: "＋ Цель",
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
                ui.add_space(24.0);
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
                ui.add_space(6.0);
                widgets::wrap_label(
                    ui,
                    theme::heading(&widgets::soft_breaks(&g.title), 17.0, theme::TEXT),
                );
                if !g.body.is_empty() {
                    ui.add_space(4.0);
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
        ui.add_space(12.0);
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
                                        15.0,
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
                ui.add_space(8.0);
                // Вторая строка эталона (#2551-ревью High): бейдж cron,
                // подпись, статус и Прошлый/Следующий одним рядом
                // (на узкой ширине ряд переносится, структура та же).
                ui.horizontal_wrapped(|ui| {
                    egui::Frame::new()
                        .fill(theme::SURFACE_HIGHEST)
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(8, 1))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&c.schedule)
                                    .monospace()
                                    .size(11.5)
                                    .color(theme::MINT),
                            );
                        });
                    if !c.schedule_ru.is_empty() {
                        ui.label(
                            RichText::new(format!("({})", c.schedule_ru))
                                .size(12.0)
                                .color(theme::TEXT_DIM),
                        );
                    }
                    if c.active {
                        ui.label(RichText::new("активно").color(theme::MINT));
                    } else {
                        ui.label(RichText::new("неактивно").color(theme::TEXT_DIM));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("Прошлый:").color(theme::TEXT_DIM));
                    ui.label(
                        RichText::new(widgets::fmt_dt_short(c.last_fire_ms))
                            .monospace()
                            .color(theme::TEXT),
                    );
                    ui.add_space(10.0);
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
        ui.add_space(10.0);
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
                            count_text,
                            button_text: "+ Новое расписание",
                            button_name: "＋ Расписание",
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
                ui.add_space(24.0);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_width_adapts_to_screen() {
        // Мобильная и обычная ширины: контент на всю доступную.
        assert_eq!(content_width(390.0), 390.0);
        assert_eq!(content_width(1024.0), 1024.0);
        // 1440: кап 1036.8 — близко к прежнему макетному 1024.
        assert!((content_width(1440.0) - 1036.8).abs() < 0.1);
        // Широкие экраны: потолок макета (D7 #2421) — контент не
        // растягивается на весь 2560, колонка capped ~1150.
        assert_eq!(content_width(2560.0), 1150.0);
        assert_eq!(content_width(5120.0), 1150.0);
    }
}

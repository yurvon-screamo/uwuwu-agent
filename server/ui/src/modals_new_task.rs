//! Модалка новой задачи (#2654 S9: вынесено из modals.rs под
//! размерный канон и сложность).

use super::app::{
    App, SaveKind, TaskMode, COMPLEXITY_OPTIONS, DEPTH_OPTIONS, KIND_OPTIONS, PRIORITY_OPTIONS,
};
use crate::fields::{enum_field, text_field, EnumFieldCfg, TextFieldCfg};
use crate::theme;
use crate::widgets;
use egui::RichText;

impl App {
    pub(crate) fn new_task_modal(&mut self, ctx: &egui::Context) {
        if !self.new_task.open {
            // Аккордеон «ПАРАМЕТРЫ» при следующем открытии свёрнут
            // (details эталона пересоздаётся с модалкой).
            crate::widgets::accordion_reset(ctx, "new_task_params");
            return;
        }
        // Прямой/черновик режимы несовместимы с не-полной глубиной (#2372).
        if self.new_task.mode != TaskMode::Normal {
            self.new_task.depth = "full".into();
        }
        let depth_on = self.new_task.mode == TaskMode::Normal;
        // Занятость attach-поля блокирует сабмит (ревью Common-1):
        // иначе ids ещё пуст, а модалка уже закрылась с потерей вложения.
        let can_create =
            !self.new_task.title.trim().is_empty() && !self.new_task.attach_statement.is_busy();
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::NewStatement);
        let outcome = widgets::modal_window(
            ctx,
            "Новая задача",
            &mut self.new_task.open,
            768.0,
            |ui, _out| {
                text_field(
                    ui,
                    TextFieldCfg {
                        label: "Название",
                        mono: false,
                        enabled: true,
                        hint: "Название новой задачи",
                    },
                    &mut self.new_task.title,
                );
                // Порядок эталона create_task_modal (#2654 S3):
                // НАЗВАНИЕ, ПОСТАНОВКА с кнопкой «Прикрепить» в её
                // шапке, ниже — свёрнутый аккордеон «ПАРАМЕТРЫ»
                // со сводкой значений. Прежде все параметры лежали
                // развёрнутыми над Постановкой.
                ui.horizontal(|ui| {
                    widgets::field_label(ui, "Постановка");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::button::Btn::new("Прикрепить")
                            .ghost()
                            .icon(crate::button::Icon::Attach)
                            .height(28.0)
                            .show(ui)
                        {
                            self.attach_focus = Some(crate::attach::AttachTarget::NewStatement);
                            #[cfg(target_arch = "wasm32")]
                            crate::web_transport::open_file_picker(attach_ctx.tx.clone());
                        }
                    });
                });
                ui.add_space(theme::SPACE_4);
                crate::attach::attach_field_widget(
                    ui,
                    &mut self.new_task.statement,
                    &mut self.new_task.attach_statement,
                    &mut self.attach_focus,
                    crate::attach::AttachTarget::NewStatement,
                    &attach_ctx,
                    crate::attach::AttachFieldCfg {
                        hint: "Опишите задачу: контекст, цель, критерии готовности",
                        rows: 5,
                        height: Some(180.0),
                        mono: true,
                        attach_button: false,
                    },
                );
                ui.add_space(theme::SPACE_12);
                // Сводка свёрнутого аккордеона — подписи выбранных
                // значений (JS updateCreateTaskSummary эталона).
                let opt_label = |opts: &[(&str, &str)], v: &str| -> String {
                    opts.iter()
                        .find(|(val, _)| *val == v)
                        .map(|(_, label)| label.to_string())
                        .unwrap_or_else(|| v.to_string())
                };
                let mode_label = match self.new_task.mode {
                    TaskMode::Normal => "Обычная",
                    TaskMode::Direct => "Прямая",
                    TaskMode::Draft => "Черновик",
                };
                let summary = format!(
                    "{} · {} · {} · {}{} · {}",
                    opt_label(&KIND_OPTIONS, &self.new_task.kind),
                    opt_label(&DEPTH_OPTIONS, &self.new_task.depth),
                    opt_label(&PRIORITY_OPTIONS, &self.new_task.priority),
                    opt_label(&COMPLEXITY_OPTIONS, &self.new_task.complexity),
                    if self.new_task.automerge {
                        " · Автомерж"
                    } else {
                        ""
                    },
                    mode_label,
                );
                let head_job = widgets::accordion_title_job("ПАРАМЕТРЫ", &summary);
                // Общий аккордеон модалок (#2654 S9): без анимации
                // CollapsingHeader (кадры харнесса/cucumber).
                let params_open = widgets::accordion_header(ui, "new_task_params", head_job);
                if params_open {
                    ui.columns(3, |cols| {
                        enum_field(
                            &mut cols[0],
                            EnumFieldCfg {
                                label: "Тип",
                                id: "new_task_kind",
                                opts: &KIND_OPTIONS,
                                enabled: true,
                            },
                            &mut self.new_task.kind,
                        );
                        enum_field(
                            &mut cols[1],
                            EnumFieldCfg {
                                label: "Глубина",
                                id: "new_task_depth",
                                opts: &DEPTH_OPTIONS,
                                enabled: depth_on,
                            },
                            &mut self.new_task.depth,
                        );
                        enum_field(
                            &mut cols[2],
                            EnumFieldCfg {
                                label: "Приоритет",
                                id: "new_task_priority",
                                opts: &PRIORITY_OPTIONS,
                                enabled: true,
                            },
                            &mut self.new_task.priority,
                        );
                    });
                    ui.columns(2, |cols| {
                        enum_field(
                            &mut cols[0],
                            EnumFieldCfg {
                                label: "Сложность",
                                id: "new_task_complexity",
                                opts: &COMPLEXITY_OPTIONS,
                                enabled: true,
                            },
                            &mut self.new_task.complexity,
                        );
                        // Автомерж — чекбокс в прямоугольном контейнере
                        // эталона (#2531 S1/S6): рамка на всю ширину
                        // колонки, мятная заливка при выборе.
                        cols[1].add_space(theme::SPACE_18);
                        widgets::checkbox_row(
                            &mut cols[1],
                            &mut self.new_task.automerge,
                            "Автомерж после прохождения гейтов",
                            "Автомерж после прохождения гейтов",
                        );
                    });
                    // Режим постановки — взаимоисключающие радио-карточки (S6 #2508).
                    widgets::field_label(ui, "Режим постановки");
                    ui.add_space(theme::SPACE_4);
                    mode_cards(ui, &mut self.new_task.mode);
                }
                // Поля «Итог» при создании нет (S6 #2508): создаётся
                // пустым, заполняется на карточке задачи.
            },
            |ui, out| {
                widgets::modal_footer(
                    ui,
                    out,
                    widgets::FooterCfg {
                        primary_text: "Создать задачу",
                        primary_name: Some("Создать"),
                        primary_enabled: can_create,
                        danger_primary: false,
                        danger_outline: false,
                        show_cancel: true,
                    },
                    |_| {},
                );
            },
        );
        if outcome.primary && can_create {
            self.save_pending = Some(SaveKind::NewTask);
            let mut payload = serde_json::json!({ "title": self.new_task.title, "statement": self.new_task.statement, "result": self.new_task.result, "kind": self.new_task.kind, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "depth": self.new_task.depth, "automerge": self.new_task.automerge, "direct": self.new_task.mode == TaskMode::Direct, "draft": self.new_task.mode == TaskMode::Draft });
            let ids = self.new_task.attach_statement.ids();
            if !ids.is_empty() {
                payload["attachment_ids"] = serde_json::json!(ids);
            }
            self.api.spawn_send(
                self.tx(),
                "POST".into(),
                format!("/api/projects/{}/tasks", self.project),
                payload,
            );
        }
    }
}

/// Радио-карточки режима постановки (S6 #2508): выбранная —
/// мятная точка и рамка, доступные имена прежних чекбоксов
/// сохранены для сценарных шагов модалки.
fn mode_cards(ui: &mut egui::Ui, mode: &mut TaskMode) {
    // Карточки эталона (#2531 S6): одна строка «радио + подпись»,
    // подзаголовков нет (прежние моноширинные подписи раздували
    // карточки и ломали выравнивание). Видимая подпись — эталонная;
    // доступное имя прежнее для сценарных шагов.
    let cards: [(TaskMode, &str, &str, &str); 3] = [
        (
            TaskMode::Normal,
            "Обычная",
            "полный пайплайн",
            "Обычная задача",
        ),
        (
            TaskMode::Direct,
            "Прямая (сразу в работу)",
            "сразу в работу",
            "Прямая задача (сразу в работе)",
        ),
        (
            TaskMode::Draft,
            "Черновик",
            "вне пайплайна до подъёма владельцем",
            "Черновик (вне пайплайна до подъёма владельцем)",
        ),
    ];
    // На узкой модалке карточки стеком: три в ряд шире клампа окна.
    let narrow = ui.available_width() < crate::page::MIN_MODAL_ROW;
    let mut render = |ui: &mut egui::Ui,
                      value: &TaskMode,
                      title: &str,
                      subtitle: &str,
                      accessible: &str,
                      row_h: f32|
     -> f32 {
        let selected = *mode == *value;
        let stroke_c = if selected { theme::MINT } else { theme::BORDER };
        let _ = subtitle;
        ui.set_width(ui.available_width());
        let frame = crate::page::card_frame(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, stroke_c))
            .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_10))
            .show(ui, |ui| {
                // Ширина фрейма — ширина ячейки грида (Low 2 ревью):
                // без set_width фрейм сжимался по контенту и трети
                // выходили разной ширины.
                ui.set_width(ui.available_width());
                // Равная высота ряда эталона: min_height фрейма по
                // общей высоте ряда, замеренной по факту переноса
                // подписей (galley с wrap, см. mode_cards ниже).
                ui.set_min_height((row_h - 20.0).max(0.0));
                // Ряд не тянется глобальной высотой контролов (34):
                // эталонная карточка — одна строка текста.
                ui.style_mut().spacing.interact_size.y = 16.0;
                ui.horizontal(|ui| {
                    // Радио пейтером (#2551 S4): кольцо с внутренней
                    // точкой у выбранного, как у радио эталона.
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                    let ring_c = if selected {
                        theme::MINT
                    } else {
                        theme::TEXT_DIM
                    };
                    ui.painter().circle_stroke(
                        dot_rect.center(),
                        6.0,
                        egui::Stroke::new(1.3, ring_c),
                    );
                    if selected {
                        ui.painter()
                            .circle_filled(dot_rect.center(), 2.6, theme::MINT);
                    }
                    ui.add_space(theme::SPACE_2);
                    // Подпись в одну строку эталона («Прямая (сразу в
                    // работу)» не переносится, #2551 S4): truncate
                    // вместо wrap; клик берёт весь фрейм ниже.
                    ui.add(
                        egui::Label::new(
                            RichText::new(title).size(theme::TEXT_12).color(theme::TEXT),
                        )
                        .truncate(),
                    );
                });
            });
        let frame_resp = frame
            .response
            .interact(egui::Sense::click())
            .accessible_name(accessible);
        if frame_resp.clicked() {
            *mode = *value;
        }
        frame.response.rect.height()
    };
    if narrow {
        for (value, title, subtitle, accessible) in &cards {
            render(ui, value, title, subtitle, accessible, 0.0);
            ui.add_space(theme::SPACE_6);
        }
    } else {
        // Ряд с зазорами эталона (#2531 Low 2): ui.columns(3) без
        // межколоночного интервала слипал рамки в одну плашку.
        // horizontal_top: обычный horizontal центрировал аллокации
        // высоты 0 по высоте ряда — карточки вставали лесенкой
        // (баг тестера раунда 1). Общая высота ряда — по факту
        // переноса подписей: galley с wrap по доступной ширине
        // одна строка с truncate в рендере), детерминированно в любом харнессе.
        ui.horizontal_top(|ui| {
            let cell = (ui.available_width() - 16.0) / 3.0;
            // Высота по ФАКТУ переноса (Common ревью раунда 3): galley
            // подписи с wrap по той же доступной ширине — число строк
            // целочисленным делением ширины не моделируется egui-wrap.
            // Замер — Одна строка, как рендер с truncate (#2551-ревью Low):
            // прежний wrap-замер раздувал ряд под две строки подписи.
            let text_h = |t: &str| {
                ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap(
                        t.to_string(),
                        egui::FontId::proportional(theme::TEXT_12),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .y
                })
            };
            let max_text_h = cards.iter().map(|c| text_h(c.1)).fold(0.0f32, f32::max);
            // Поля фрейма (20 = 2×10) + высота строки (радио 16 / текст).
            let row_h = 20.0 + max_text_h.max(16.0);
            for (value, title, subtitle, accessible) in &cards {
                ui.allocate_ui_with_layout(
                    egui::vec2(cell, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| render(ui, value, title, subtitle, accessible, row_h),
                );
                ui.add_space(theme::SPACE_8);
            }
        });
    }
}

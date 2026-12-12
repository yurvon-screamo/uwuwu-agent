//! Доска и карточка задачи (#1531 С7): рендер колонок и карточки.

use super::app::{
    actor_label, enum_combo, group_of, stage_label, App, ReasonModal, COMPLEXITY_OPTIONS,
    DEPTH_OPTIONS, GROUPS, KIND_OPTIONS, PRIORITY_OPTIONS,
};
use crate::api::TaskRow;
use crate::theme;
use egui::{RichText, ScrollArea};

/// Человеческая подпись статуса (#2373): сырые имена канона — машине.
fn status_label(s: &str) -> &str {
    match s {
        "Draft" => "Черновик",
        "Analys" => "Аналитика",
        "Review Analys" => "Ревью аналитики",
        "Todo" => "К выполнению",
        "Design" => "Дизайн",
        "Plan review" => "Ревью плана",
        "In Progress" => "В работе",
        "Result review" => "Ревью кода",
        "Testing" => "Тестирование",
        "Testing review" => "Ревью тестов",
        "Review" => "Проверка владельцем",
        "Done" => "Готово",
        "Needs attention" => "Требуется внимание",
        "Wait" => "Пауза",
        "Deleted" => "Удалена",
        _ => s,
    }
}

fn option_label<'a>(v: &'a str, opts: &'a [(&str, &str)]) -> &'a str {
    opts.iter()
        .find(|(k, _)| *k == v)
        .map(|(_, l)| *l)
        .unwrap_or(v)
}

/// Канонические имена статусов ↔ домен (#2373): кнопки карточки строятся
/// по `can_transition_with` домена, имена — локальная таблица UI.
const STATUS_PAIRS: [(uwuwu_domain::Status, &str); 15] = [
    (uwuwu_domain::Status::Draft, "Draft"),
    (uwuwu_domain::Status::Analys, "Analys"),
    (uwuwu_domain::Status::ReviewAnalys, "Review Analys"),
    (uwuwu_domain::Status::Todo, "Todo"),
    (uwuwu_domain::Status::Design, "Design"),
    (uwuwu_domain::Status::ReviewPlan, "Plan review"),
    (uwuwu_domain::Status::InProgress, "In Progress"),
    (uwuwu_domain::Status::ReviewResult, "Result review"),
    (uwuwu_domain::Status::Testing, "Testing"),
    (uwuwu_domain::Status::ReviewTesting, "Testing review"),
    (uwuwu_domain::Status::UserReview, "Review"),
    (uwuwu_domain::Status::Done, "Done"),
    (uwuwu_domain::Status::NeedsAttention, "Needs attention"),
    (uwuwu_domain::Status::Wait, "Wait"),
    (uwuwu_domain::Status::Deleted, "Deleted"),
];

fn status_of(raw: &str) -> Option<uwuwu_domain::Status> {
    STATUS_PAIRS
        .iter()
        .find(|(_, name)| *name == raw)
        .map(|(s, _)| *s)
}

fn status_name(s: uwuwu_domain::Status) -> &'static str {
    STATUS_PAIRS
        .iter()
        .find(|(st, _)| *st == s)
        .map(|(_, name)| *name)
        .unwrap_or("—")
}

/// Легальные цели перехода из текущего статуса (#2373): канон домена
/// (`can_transition_with` с direct/depth строки), минус вход в Needs
/// attention (агентский вопрос, не кнопка владельца) и минус Deleted
/// (её ведёт «Удалить» с подтверждением). Из Needs attention — только
/// стадия-источник (сервер форсит то же); без prev — resume-набор.
fn transition_targets(card: &crate::api::TaskCard) -> Vec<uwuwu_domain::Status> {
    use uwuwu_domain::Status as S;
    let Some(current) = status_of(&card.status) else {
        return Vec::new();
    };
    if current == S::NeedsAttention {
        if let Some(prev) = card
            .prev_status
            .as_deref()
            .and_then(status_of)
            .filter(|p| *p != S::NeedsAttention)
        {
            return vec![prev];
        }
        return STATUS_PAIRS
            .iter()
            .map(|(s, _)| *s)
            .filter(|s| S::can_resume_after_answer(*s))
            .collect();
    }
    let depth = match card.depth.as_str() {
        "lite" => uwuwu_domain::Depth::Lite,
        "fast" => uwuwu_domain::Depth::Fast,
        _ => uwuwu_domain::Depth::Full,
    };
    STATUS_PAIRS
        .iter()
        .map(|(s, _)| *s)
        .filter(|to| {
            *to != current
                && *to != S::NeedsAttention
                && *to != S::Deleted
                && S::can_transition_with(current, *to, card.direct, depth)
        })
        .collect()
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Колонки доски (#2368): обычный вид — шесть групп; детальный вид
/// раскрывает «В работе» в подколонки по статусам (задачи не прячутся).
fn board_columns_data(board: &[TaskRow], detail: bool) -> Vec<(String, Vec<TaskRow>)> {
    let mut out = Vec::new();
    for (gi, (name, statuses)) in GROUPS.iter().enumerate() {
        if detail && *name == "В работе" {
            for st in *statuses {
                out.push((
                    (*st).to_string(),
                    board.iter().filter(|t| t.status == *st).cloned().collect(),
                ));
            }
        } else {
            out.push((
                (*name).to_string(),
                board
                    .iter()
                    .filter(|t| group_of(&t.status) == gi)
                    .cloned()
                    .collect(),
            ));
        }
    }
    out
}

impl App {
    pub(crate) fn board_view(&mut self, ui: &mut egui::Ui) {
        if self.card.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
                .show(ui, |ui| {
                    crate::backdrop::paint(ui.painter(), ui.max_rect());
                    if ui.button("← К доске").clicked() {
                        self.card = None;
                    }
                    if self.card.is_some() {
                        self.card_view(ui);
                    }
                });
            return;
        }
        let detail = self.detail_work;
        let columns_data = board_columns_data(&self.board, detail);
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
            .show(ui, |ui| {
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                let (c, t) = self.board_columns(ui, &columns_data, detail);
                clicked = c;
                toggle_detail = t;
            });
        if toggle_detail {
            self.detail_work = !self.detail_work;
        }
        if let Some(n) = clicked {
            // Видимый отклик на клик до ответа сервера (#2368).
            self.status_line = "Загружаем задачу…".into();
            self.api.spawn_card(self.tx(), n);
        }
    }

    /// Карточка строки доски: рамка + мета; возвращает клик.
    fn board_card(ui: &mut egui::Ui, t: &TaskRow) -> bool {
        // Ширина карточки = ширина колонки/стека минус рамка и поля (#2368):
        // без явного ограничения Frame растягивается по самому длинному
        // слову заголовка и уезжает за край на узком экране.
        let max_w = (ui.available_width() - 18.0).max(40.0);
        let mut num_clicked = false;
        // Карточка макета (#2370): полупрозрачная поверхность поверх
        // атмосферы; в «Требует внимания» — красноватые тон и рамка.
        let danger = t.status == "Needs attention";
        let (fill, stroke_c) = if danger {
            (
                egui::Color32::from_rgba_unmultiplied(44, 24, 27, 238),
                theme::alpha(theme::ERROR, 170),
            )
        } else {
            (theme::alpha(theme::SURFACE, 238), theme::BORDER)
        };
        let resp = egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke_c))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                // Frame по умолчанию top_down_justified: Label наследует
                // justify=true и растягивает строки на всю ширину (#2368).
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(max_w);
                    // Явный Wrap (#2368): в вертикальном стеке Frame иначе не
                    // ограничивает ширину лейбла и заголовок уезжает за край.
                    // Номер — кликабельная ссылка на карточку (#2368, поле
                    // поиска по номеру удалено по слову владельца).
                    // Номер и заголовок одним абзацем (#2370): номер —
                    // кликабельная ссылка (#2368), заголовок обтекает.
                    ui.horizontal_wrapped(|ui| {
                        let num = ui.add(
                            egui::Label::new(
                                RichText::new(format!("#{} ", t.number)).color(theme::TEXT_DIM),
                            )
                            .sense(egui::Sense::click()),
                        );
                        if num.clicked() {
                            num_clicked = true;
                        }
                        // Подчёркивание номера при наведении (#2368): без него
                        // кликабельность не видна вообще.
                        if num.hovered() {
                            let r = num.rect;
                            ui.painter().line_segment(
                                [
                                    egui::pos2(r.left(), r.bottom() + 1.0),
                                    egui::pos2(r.right(), r.bottom() + 1.0),
                                ],
                                egui::Stroke::new(1.0, theme::MINT),
                            );
                        }
                        num.on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.add(
                            egui::Label::new(RichText::new(&t.title))
                                .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                    });
                    ui.add_space(4.0);
                    // Пилюли свойств (#2370 + #2373): приоритет, тип, сложность —
                    // подписи из канонических опций, цвета макета; стадия или
                    // человеческий статус — пилюля следом.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let prio_raw = if t.priority.is_empty() {
                            "medium"
                        } else {
                            &t.priority
                        };
                        let (_, ppill) = theme::priority_pill(prio_raw);
                        crate::widgets::pill(
                            ui,
                            option_label(prio_raw, &PRIORITY_OPTIONS),
                            &ppill,
                        );
                        let kind_raw = t.kind.as_deref().unwrap_or("feature");
                        let (_, kpill) = theme::kind_pill(kind_raw);
                        crate::widgets::pill(ui, option_label(kind_raw, &KIND_OPTIONS), &kpill);
                        let cx_raw = if t.complexity.is_empty() {
                            "regular"
                        } else {
                            &t.complexity
                        };
                        crate::widgets::pill(
                            ui,
                            option_label(cx_raw, &COMPLEXITY_OPTIONS),
                            &theme::pill_dim(),
                        );
                        if let Some(stage) = &t.stage_slot {
                            crate::widgets::pill(
                                ui,
                                stage_label(stage),
                                &theme::pill(theme::SKY),
                            );
                        } else {
                            crate::widgets::pill(
                                ui,
                                status_label(&t.status),
                                &theme::pill(theme::status_accent(&t.status)),
                            );
                        }
                    });
                });
            })
            .response;
        // Hover-подсветка карточки с анимацией (#2368): рамка плавно
        // уходит в мятную, карточка чуть светлеет; курсор — рука.
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id, resp.hovered(), 0.15);
        if hover_t > 0.01 {
            let stroke = egui::Stroke::new(1.0, lerp_color(theme::BORDER, theme::MINT, hover_t));
            ui.painter().rect(
                resp.rect,
                egui::CornerRadius::ZERO,
                egui::Color32::from_rgba_unmultiplied(30, 35, 39, (28.0 * hover_t) as u8),
                stroke,
                egui::StrokeKind::Inside,
            );
            // Кинетическая рельса макета (DESIGN.md): вертикальный
            // градиент mint→sky у левого края при наведении.
            let r = resp.rect;
            let seg = 10;
            for i in 0..seg {
                let y0 = r.top() + r.height() * i as f32 / seg as f32;
                let y1 = r.top() + r.height() * (i + 1) as f32 / seg as f32;
                let c = lerp_color(theme::MINT, theme::SKY, i as f32 / (seg - 1) as f32);
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(r.left() + 1.0, y0),
                        egui::pos2(r.left() + 4.0, y1),
                    ),
                    egui::CornerRadius::ZERO,
                    theme::alpha(c, (220.0 * hover_t) as u8),
                );
            }
        }
        let frame_clicked = resp.clicked();
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        num_clicked || frame_clicked
    }

    /// Заголовок колонки доски: имя, счётчик; на «В работе» (а в детальном
    /// виде — на первой её подколонке) кнопка группировки (#2368).
    fn column_header(col: &mut egui::Ui, name: &str, count: usize, detail: bool) -> bool {
        let danger = name == "Требуется внимания";
        let toggle_point = name == "В работе" || (detail && name == "Design");
        let mut toggled = false;
        col.horizontal(|col| {
            col.label(
                RichText::new(if danger {
                    format!("● {name}")
                } else {
                    name.to_string()
                })
                .strong()
                .color(if danger { theme::ERROR } else { theme::TEXT }),
            );
            col.with_layout(egui::Layout::right_to_left(egui::Align::Center), |col| {
                crate::widgets::count_chip(
                    col,
                    &count.to_string(),
                    if danger {
                        theme::ERROR
                    } else {
                        theme::TEXT_DIM
                    },
                );
                if toggle_point {
                    let label = if detail {
                        "Свернуть ⌄"
                    } else {
                        "Развернуть ↕"
                    };
                    let btn = egui::Button::new(RichText::new(label).color(theme::MINT).small())
                        .fill(theme::alpha(theme::SURFACE_HIGH, 150))
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::ZERO);
                    toggled = col.add(btn).clicked();
                }
            });
        });
        toggled
    }

    /// Рамка колонки макета (#2370): полупрозрачная панель, у красной
    /// группы — красная рамка; внутри шапка, hairline и скролл карточек.
    fn column_frame(
        ui: &mut egui::Ui,
        name: &str,
        salt: String,
        rows: &[TaskRow],
        detail: bool,
    ) -> (Option<i64>, bool) {
        let danger = name == "Требуется внимания";
        let mut clicked: Option<i64> = None;
        let mut toggled = false;
        let (fill, stroke) = if danger {
            (
                egui::Color32::from_rgba_unmultiplied(26, 15, 17, 205),
                theme::alpha(theme::ERROR, 170),
            )
        } else {
            (theme::alpha(theme::SURFACE_LOW, 205), theme::BORDER)
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                if Self::column_header(ui, name, rows.len(), detail) {
                    toggled = true;
                }
                ui.separator();
                ScrollArea::vertical()
                    .id_salt(salt)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if rows.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space((ui.available_height() * 0.35).max(0.0));
                                ui.label(RichText::new("пусто").color(theme::TEXT_DIM));
                            });
                        }
                        for t in rows {
                            if Self::board_card(ui, t) {
                                clicked = Some(t.number);
                            }
                            ui.add_space(8.0);
                        }
                    });
            });
        (clicked, toggled)
    }

    /// Колонки доски: заголовки и карточки; возвращает (кликнутую, тоггл детализации).
    fn board_columns(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        // Узкий экран (#2368): колонки сжимаются до букв на строку —
        // группы идут вертикальным стеком на всю ширину.
        if ui.available_width() < 900.0 {
            ScrollArea::vertical()
                .id_salt("board-stack")
                .show(ui, |ui| {
                    for (ci, (name, rows)) in columns_data.iter().enumerate() {
                        let (c, t) =
                            Self::column_frame(ui, name, format!("board-stack-{ci}"), rows, detail);
                        if let Some(n) = c {
                            clicked = Some(n);
                        }
                        toggle_detail |= t;
                        ui.add_space(12.0);
                    }
                });
            return (clicked, toggle_detail);
        }
        ui.columns(columns_data.len(), |cols| {
            for (ci, (name, rows)) in columns_data.iter().enumerate() {
                let col = &mut cols[ci];
                let (c, t) = Self::column_frame(col, name, format!("board-col-{ci}"), rows, detail);
                if let Some(n) = c {
                    clicked = Some(n);
                }
                toggle_detail |= t;
            }
        });
        (clicked, toggle_detail)
    }

    fn close_button(&self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        // «Закрыть» — сразу, без вопроса о причине (#2373).
        if ui
            .button(RichText::new("Закрыть").color(theme::ERROR))
            .clicked()
        {
            self.api.spawn_send(
                self.tx(),
                "POST".into(),
                format!("/api/tasks/{}/close", card.number),
                serde_json::json!({ "reason": "" }),
            );
        }
    }

    fn reopen_modal(&mut self, card: &crate::api::TaskCard) {
        self.reason_modal = ReasonModal {
            open: true,
            action: "reopen".into(),
            number: card.number,
            reason: String::new(),
        };
    }

    /// Шапка карточки: номер и кнопки переходов по канону (#2373, слово
    /// владельца): каждая легальная следующая стадия — кнопка, невозможных
    /// кнопок нет; «Закрыть» — у Todo/Wait/Needs attention/Review по списку
    /// владельца; Done — возврат через reopen, Deleted — восстановление.
    fn card_header(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("#{}", card.number))
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
            // Кнопки переходов по канону домена (#2373, слово владельца):
            // каждая легальная следующая стадия — кнопка; невозможных
            // кнопок нет. Из Needs attention — только в стадию-источник
            // и только через причину (owner_answer).
            for to in transition_targets(card) {
                let name = status_name(to);
                if ui.button(status_label(name)).clicked() {
                    if card.status == "Needs attention" {
                        self.reason_modal = ReasonModal {
                            open: true,
                            action: format!("status:{name}"),
                            number: card.number,
                            reason: String::new(),
                        };
                    } else {
                        self.params_patch(card, serde_json::json!({ "status": name }));
                    }
                }
            }
            if card.status == "Done" && ui.button("Вернуть в работу").clicked() {
                self.reopen_modal(card);
            }
            if matches!(
                card.status.as_str(),
                "Todo" | "Wait" | "Needs attention" | "Review"
            ) {
                self.close_button(ui, card);
            }
            if card.status != "Deleted" && ui.button("Удалить").clicked() {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "delete".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if card.status == "Deleted" && ui.button("Восстановить").clicked() {
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    format!("/api/tasks/{}/restore", card.number),
                    serde_json::json!({}),
                );
            }
        });
    }

    /// Строка статуса в «Параметры»: комбо + PATCH без оптимизма.
    /// Статус в «Параметрах» — только показ (#2373): переходы живут
    /// кнопками в шапке карточки, комбо удалено по слову владельца.
    fn params_status(&self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.label("Статус");
        ui.label(status_label(&card.status));
        ui.end_row();
    }

    fn params_patch(&self, card: &crate::api::TaskCard, body: serde_json::Value) {
        self.api.spawn_send(
            self.tx(),
            "PATCH".into(),
            format!("/api/tasks/{}", card.number),
            body,
        );
    }

    /// Enum-строка «Параметров»: комбо + PATCH при смене (#2372).
    #[allow(clippy::too_many_arguments)]
    fn params_enum(
        &self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        label: &str,
        id: &str,
        current: String,
        field: &str,
        opts: &[(&str, &str)],
    ) {
        let label_resp = ui.label(label);
        let mut v = current.clone();
        enum_combo(ui, id, &mut v, opts, Some(label_resp.id));
        if v != current {
            self.params_patch(card, serde_json::json!({ field: v }));
        }
        ui.end_row();
    }

    /// Таблица «Параметры» карточки: статус и enum-поля редактируемы (#2372),
    /// пустое показывает дефолт создания; ветка/PR/direct — показ фабрики.
    fn card_params(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.vertical(|ui| {
            ui.label(RichText::new("Параметры").strong().color(theme::MINT));
            egui::Grid::new("params").num_columns(2).show(ui, |ui| {
                self.params_status(ui, card);
                self.params_enum(
                    ui,
                    card,
                    "Тип",
                    "param_kind",
                    card.kind.clone().unwrap_or_else(|| "feature".into()),
                    "kind",
                    &KIND_OPTIONS,
                );
                self.params_enum(
                    ui,
                    card,
                    "Приоритет",
                    "param_priority",
                    if card.priority.is_empty() {
                        "medium".into()
                    } else {
                        card.priority.clone()
                    },
                    "priority",
                    &PRIORITY_OPTIONS,
                );
                self.params_enum(
                    ui,
                    card,
                    "Сложность",
                    "param_complexity",
                    if card.complexity.is_empty() {
                        "regular".into()
                    } else {
                        card.complexity.clone()
                    },
                    "complexity",
                    &COMPLEXITY_OPTIONS,
                );
                self.params_enum(
                    ui,
                    card,
                    "Глубина",
                    "param_depth",
                    if card.depth.is_empty() {
                        "full".into()
                    } else {
                        card.depth.clone()
                    },
                    "depth",
                    &DEPTH_OPTIONS,
                );
                ui.label("Direct");
                ui.label(if card.direct { "да" } else { "нет" });
                ui.end_row();
                let mut automerge = card.automerge;
                // Текст чекбокса — его доступное имя (#2371); отдельная
                // строка-подпись рядом дублировала бы имя в дереве.
                if ui.checkbox(&mut automerge, "Автомерж").changed() {
                    self.params_patch(card, serde_json::json!({ "automerge": automerge }));
                }
                ui.end_row();
                ui.label("Ветка");
                ui.label(card.branch.clone().unwrap_or_else(|| "—".into()));
                ui.end_row();
                ui.label("PR");
                match &card.pr {
                    Some(pr) => {
                        ui.hyperlink(pr.clone());
                    }
                    None => {
                        ui.label("—");
                    }
                }
                ui.end_row();
            });
        });
    }

    /// Лента комментариев с фильтрами по актору и отправкой ответа.
    fn card_comments(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.separator();
        ui.label(RichText::new("Комментарии").strong().color(theme::MINT));
        ui.horizontal(|ui| {
            let mut kinds: Vec<String> =
                card.comments.iter().map(|c| c.actor_kind.clone()).collect();
            kinds.sort();
            kinds.dedup();
            for f in std::iter::once("Все".to_string()).chain(kinds.iter().cloned()) {
                if ui
                    .selectable_label(self.comment_filter == f, actor_label(&f))
                    .clicked()
                {
                    self.comment_filter = f.clone();
                }
            }
        });
        for c in &card.comments {
            if self.comment_filter != "Все" && c.actor_kind != self.comment_filter {
                continue;
            }
            ui.label(
                RichText::new(format!("{} · {}", actor_label(&c.actor_kind), c.created_ms))
                    .color(theme::TEXT_DIM)
                    .small(),
            );
            egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.commonmark, &c.body);
            if ui.small_button("Ответить").clicked() {
                self.reply_to = Some(c.id);
            }
            ui.separator();
        }
        if let Some(rid) = self.reply_to {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Ответ на комментарий #{rid}")).color(theme::TEXT_DIM),
                );
                if ui.small_button("Снять ответ").clicked() {
                    self.reply_to = None;
                }
            });
        }
        ui.text_edit_multiline(&mut self.comment_text)
            .accessible_name("Новый комментарий");
        if ui.button("Отправить").clicked() && !self.comment_text.trim().is_empty() {
            let text = self.comment_text.clone();
            let mut payload = serde_json::json!({ "text": text });
            if let Some(rid) = self.reply_to {
                payload["reply_to"] = serde_json::json!(rid.to_string());
            }
            self.api.spawn_send(
                self.tx(),
                "POST".into(),
                format!("/api/tasks/{}/comments", card.number),
                payload,
            );
            self.awaiting_comment = true;
        }
    }

    fn itog_block(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.label(RichText::new("Итог").strong().color(theme::MINT));
        if card.result.trim().is_empty() {
            ui.label(RichText::new("Итога ещё нет.").color(theme::TEXT_DIM));
        } else {
            egui_commonmark::CommonMarkViewer::new().show(
                ui,
                &mut self.commonmark,
                &card.result.clone(),
            );
        }
    }

    pub(crate) fn card_view(&mut self, ui: &mut egui::Ui) {
        let Some(card) = self.card.clone() else {
            return;
        };
        self.card_header(ui, &card);
        ui.label(RichText::new(&card.title).size(22.0).strong());
        ui.separator();
        // Итог и Параметры — две колонки над постановкой (#2373); узкий
        // экран складывает их вертикально. Прежнее превью «Итога» из тела
        // было дублем — теперь блок берётся из явного поля result.
        // Итог — сверху слева от «Параметров» двумя столбцами (#2373, слово
        // владельца): итог виден сразу, постановка — под ними.
        if ui.available_width() < 900.0 {
            self.itog_block(ui, &card);
            ui.separator();
            self.card_params(ui, &card);
        } else {
            ui.columns(2, |cols| {
                self.itog_block(&mut cols[0], &card);
                self.card_params(&mut cols[1], &card);
            });
        }
        ui.separator();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Постановка").strong().color(theme::MINT));
                egui_commonmark::CommonMarkViewer::new().show(
                    ui,
                    &mut self.commonmark,
                    &card.statement.clone(),
                );
                self.card_comments(ui, &card);
            });
    }
}

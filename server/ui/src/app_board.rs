//! Доска и карточка задачи (#1531 С7): рендер колонок и карточки.

use super::app::{
    actor_label, enum_combo, enum_combo_w, group_of, stage_label, App, ReasonModal,
    COMPLEXITY_OPTIONS, DEPTH_OPTIONS, GROUPS, KIND_OPTIONS, PRIORITY_OPTIONS, STATUSES,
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
        let max_w = (ui.available_width() - 24.0).max(40.0);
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
                    ui.add_space(6.0);
                    // Пилюли свойств (#2370 + #2373): приоритет, тип, сложность —
                    // подписи из канонических опций, цвета макета; стадия или
                    // человеческий статус — пилюля следом. Упаковка по ширине
                    // карточки — pill_pack (horizontal_wrapped здесь не жмёт).
                    let prio_raw = if t.priority.is_empty() {
                        "medium"
                    } else {
                        &t.priority
                    };
                    let (_, ppill) = theme::priority_pill(prio_raw);
                    let kind_raw = t.kind.as_deref().unwrap_or("feature");
                    let (_, kpill) = theme::kind_pill(kind_raw);
                    let cx_raw = if t.complexity.is_empty() {
                        "regular"
                    } else {
                        &t.complexity
                    };
                    let stage_item = match &t.stage_slot {
                        Some(s) => (stage_label(s).to_string(), theme::pill(theme::SKY)),
                        None => (
                            status_label(&t.status).to_string(),
                            theme::pill(theme::status_accent(&t.status)),
                        ),
                    };
                    crate::widgets::pill_pack(
                        ui,
                        max_w,
                        vec![
                            (option_label(prio_raw, &PRIORITY_OPTIONS).to_string(), ppill),
                            (option_label(kind_raw, &KIND_OPTIONS).to_string(), kpill),
                            (
                                option_label(cx_raw, &COMPLEXITY_OPTIONS).to_string(),
                                theme::pill_dim(),
                            ),
                            stage_item,
                        ],
                    );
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
        fill_height: bool,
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
                    // Мобильный стек: колонка по контенту, не на весь вьюпорт.
                    .auto_shrink([!fill_height, !fill_height])
                    .show(ui, |ui| {
                        if rows.is_empty() {
                            ui.vertical_centered(|ui| {
                                // Десктоп: пусто по центру колонки; мобильный
                                // стек: компактная строка, без растяжки.
                                let sp = if fill_height {
                                    (ui.available_height() * 0.35).max(0.0)
                                } else {
                                    8.0
                                };
                                ui.add_space(sp);
                                ui.label(RichText::new("пусто").color(theme::TEXT_DIM));
                                if !fill_height {
                                    ui.add_space(8.0);
                                }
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
                        let (c, t) = Self::column_frame(
                            ui,
                            name,
                            format!("board-stack-{ci}"),
                            rows,
                            detail,
                            false,
                        );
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
                let (c, t) =
                    Self::column_frame(col, name, format!("board-col-{ci}"), rows, detail, true);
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
        if crate::widgets::danger_button(ui, "◎  Закрыть") {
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if card.status != "Deleted"
                    && crate::widgets::text_button(
                        ui,
                        RichText::new("Удалить").color(theme::alpha(theme::ERROR, 200)),
                    )
                {
                    self.reason_modal = ReasonModal {
                        open: true,
                        action: "delete".into(),
                        number: card.number,
                        reason: String::new(),
                    };
                }
                if card.status == "Deleted"
                    && crate::widgets::text_button(
                        ui,
                        RichText::new("Восстановить").color(theme::MINT),
                    )
                {
                    self.api.spawn_send(
                        self.tx(),
                        "POST".into(),
                        format!("/api/tasks/{}/restore", card.number),
                        serde_json::json!({}),
                    );
                }
            });
        });
    }

    /// Строка статуса в «Параметры»: комбо + PATCH без оптимизма.
    /// Статус в «Параметрах» — только показ (#2373): переходы живут
    /// кнопками в шапке карточки, комбо удалено по слову владельца.
    /// Статус в «Параметрах» — только показ пилюлей (#2373): переходы
    /// живут кнопками в шапке карточки, комбо удалено по слову владельца.
    fn params_status(
        &self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        _label_id: egui::Id,
    ) {
        let accent = theme::status_accent(&card.status);
        crate::widgets::pill(ui, status_label(&card.status), &theme::pill(accent));
    }

    fn params_patch(&self, card: &crate::api::TaskCard, body: serde_json::Value) {
        self.api.spawn_send(
            self.tx(),
            "PATCH".into(),
            format!("/api/tasks/{}", card.number),
            body,
        );
    }

    /// Enum-значение «Параметров»: комбо + PATCH при смене (#2372);
    /// подпись строки рисует param_row вызывающего.
    #[allow(clippy::too_many_arguments)]
    fn params_enum(
        &self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        label_id: egui::Id,
        id: &str,
        current: String,
        field: &str,
        opts: &[(&str, &str)],
    ) {
        let mut v = current.clone();
        enum_combo_w(ui, id, &mut v, opts, 210.0, Some(label_id));
        if v != current {
            self.params_patch(card, serde_json::json!({ field: v }));
        }
    }

    /// Строка панели параметров: подпись слева (её id — доступное имя
    /// значения, #2371), значение справа.
    fn param_row(
        ui: &mut egui::Ui,
        label: &str,
        value: impl FnOnce(&mut egui::Ui, egui::Id),
    ) {
        ui.horizontal(|ui| {
            let lab = ui.label(RichText::new(label).color(theme::TEXT_DIM));
            let lab_id = lab.id;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                value(ui, lab_id);
            });
        });
        ui.add_space(7.0);
    }

    /// Панель «Параметры» макета (#2370): статус и enum-поля редактируемы
    /// (#2372), пустое показывает дефолт создания; ветка/PR/direct — показ.
    fn card_params(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 215))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ПАРАМЕТРЫ")
                            .monospace()
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("ЗАДАЧА-{}", card.number))
                                .monospace()
                                .size(12.0)
                                .color(theme::MINT),
                        );
                    });
                });
                ui.separator();
                ui.add_space(6.0);
                Self::param_row(ui, "Статус", |ui, lab| self.params_status(ui, card, lab));
                Self::param_row(ui, "Тип", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        lab,
                        "param_kind",
                        card.kind.clone().unwrap_or_else(|| "feature".into()),
                        "kind",
                        &KIND_OPTIONS,
                    );
                });
                let prio = if card.priority.is_empty() {
                    "medium".to_string()
                } else {
                    card.priority.clone()
                };
                Self::param_row(ui, "Приоритет", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        lab,
                        "param_priority",
                        prio,
                        "priority",
                        &PRIORITY_OPTIONS,
                    );
                });
                Self::param_row(ui, "Ветка", |ui, _lab| {
                    ui.label(
                        RichText::new(card.branch.clone().unwrap_or_else(|| "—".into()))
                            .monospace()
                            .color(theme::SKY),
                    );
                });
                Self::param_row(ui, "PR", |ui, _lab| match &card.pr {
                    Some(pr) => {
                        ui.hyperlink(pr.clone());
                    }
                    None => {
                        ui.label(RichText::new("—").color(theme::TEXT_DIM));
                    }
                });
                Self::param_row(ui, "Автомерж", |ui, lab| {
                    let mut am = card.automerge;
                    if ui.checkbox(&mut am, "").labelled_by(lab).changed() {
                        self.params_patch(card, serde_json::json!({ "automerge": am }));
                    }
                });
                let cx = if card.complexity.is_empty() {
                    "regular".to_string()
                } else {
                    card.complexity.clone()
                };
                Self::param_row(ui, "Сложность", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        lab,
                        "param_complexity",
                        cx,
                        "complexity",
                        &COMPLEXITY_OPTIONS,
                    );
                });
                let depth = if card.depth.is_empty() {
                    "full".to_string()
                } else {
                    card.depth.clone()
                };
                Self::param_row(ui, "Глубина", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        lab,
                        "param_depth",
                        depth,
                        "depth",
                        &DEPTH_OPTIONS,
                    );
                });
                Self::param_row(ui, "Direct", |ui, _lab| {
                    if card.direct {
                        crate::widgets::pill(ui, "да", &theme::pill(theme::MINT));
                    } else {
                        crate::widgets::pill(ui, "нет", &theme::pill_dim());
                    }
                });
            });
    }

    /// Панель секции тела (#2370): моноширинный заголовок в цвете
    /// секции (Итог — mint, Постановка — sky) + hairline + markdown.
    fn section_panel(&mut self, ui: &mut egui::Ui, title: &str, md: &str) {
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 205))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                if !title.is_empty() {
                    let color = if title.eq_ignore_ascii_case("Итог") {
                        theme::MINT
                    } else if title.eq_ignore_ascii_case("Постановка") {
                        theme::SKY
                    } else {
                        theme::TEXT_DIM
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("◈").color(color));
                        ui.label(
                            RichText::new(title.to_uppercase())
                                .monospace()
                                .size(12.0)
                                .color(color),
                        );
                    });
                    ui.separator();
                }
                egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.commonmark, md);
            });
        ui.add_space(12.0);
    }

    /// Комментарии макета (#2370): вкладки по ролям со счётчиками,
    /// карточки с иконкой актора и датой, форма ответа внизу.
    fn card_comments(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Комментарии").size(18.0).strong());
            crate::widgets::count_chip(ui, &card.comments.len().to_string(), theme::TEXT);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("по времени")
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT_DIM),
                );
            });
        });
        ui.add_space(6.0);
        // Вкладки: «Все» + присутствующие роли в каноническом порядке;
        // роли вне списка (system/unknown/кастом) — следом по алфавиту.
        let mut tabs: Vec<String> = vec!["Все".to_string()];
        for k in TAB_KINDS {
            if card.comments.iter().any(|c| c.actor_kind == *k) {
                tabs.push(k.to_string());
            }
        }
        let mut extra: Vec<String> = card
            .comments
            .iter()
            .map(|c| c.actor_kind.clone())
            .filter(|k| !tabs.contains(k))
            .collect();
        extra.sort();
        extra.dedup();
        tabs.extend(extra);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for f in tabs {
                let n = if f == "Все" {
                    card.comments.len()
                } else {
                    card.comments.iter().filter(|c| c.actor_kind == f).count()
                };
                let active = self.comment_filter == f;
                let text = RichText::new(format!("{}  {}", tab_label(&f), n)).color(if active {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                });
                let btn = egui::Button::new(text)
                    .fill(if active {
                        theme::SURFACE_HIGHEST
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(egui::CornerRadius::ZERO);
                if ui.add(btn).clicked() {
                    self.comment_filter = f.clone();
                }
            }
        });
        ui.separator();
        let mut shown = 0usize;
        for c in &card.comments {
            if self.comment_filter != "Все" && c.actor_kind != self.comment_filter {
                continue;
            }
            shown += 1;
            self.comment_item(ui, c);
        }
        if shown == 0 {
            ui.label(RichText::new("пусто").color(theme::TEXT_DIM));
            ui.add_space(12.0);
        }
        // Форма нового комментария (#2370): панель, подсказка, «Отправить».
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 215))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                if let Some(rid) = self.reply_to {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Ответ на комментарий #{rid}"))
                                .color(theme::TEXT_DIM),
                        );
                        if crate::widgets::text_button(
                            ui,
                            RichText::new("Снять ответ").color(theme::MINT),
                        ) {
                            self.reply_to = None;
                        }
                    });
                }
                ui.add(
                    egui::TextEdit::multiline(&mut self.comment_text)
                        .hint_text("Написать комментарий...")
                        .accessible_name("Новый комментарий")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can = !self.comment_text.trim().is_empty();
                    if crate::widgets::primary_button_enabled(ui, "▷  Отправить", can) {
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
                });
            });
    }

    /// Карточка одного комментария: иконка-глиф актора, автор, дата, тело.
    fn comment_item(&mut self, ui: &mut egui::Ui, c: &crate::api::CommentRow) {
        let (glyph, tint) = actor_glyph(&c.actor_kind);
        let mut reply = false;
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 205))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::new()
                        .fill(theme::alpha(tint, 24))
                        .stroke(egui::Stroke::new(1.0, theme::alpha(tint, 160)))
                        .corner_radius(egui::CornerRadius::same(255))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.label(RichText::new(glyph).color(tint).size(12.0));
                        });
                    ui.label(RichText::new(actor_label(&c.actor_kind)).size(13.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(crate::widgets::fmt_dt(c.created_ms))
                                .monospace()
                                .size(12.0)
                                .color(theme::TEXT_DIM),
                        );
                    });
                });
                egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.commonmark, &c.body);
                if crate::widgets::text_button(
                    ui,
                    RichText::new("Ответить").small().color(theme::TEXT_DIM),
                ) {
                    reply = true;
                }
            });
        if reply {
            self.reply_to = Some(c.id);
        }
        ui.add_space(10.0);
    }

    pub(crate) fn card_view(&mut self, ui: &mut egui::Ui) {
        let Some(card) = self.card.clone() else {
            return;
        };
        if crate::widgets::text_button(ui, RichText::new("←  Доска").color(theme::TEXT_DIM))
        {
            self.card = None;
            return;
        }
        ui.add_space(10.0);
        crate::widgets::eyebrow(ui, "◈", &format!("TASK  //  ЗАДАЧА-{}", card.number));
        ui.add_space(6.0);
        ui.scope(|ui| {
            ui.set_width(ui.available_width().min(980.0));
            ui.add(
                egui::Label::new(RichText::new(&card.title).size(26.0).strong())
                    .wrap_mode(egui::TextWrapMode::Wrap),
            );
        });
        ui.add_space(10.0);
        self.card_header(ui, &card);
        ui.add_space(14.0);
        // Итог и Параметры — две колонки над постановкой (#2373, слово
        // владельца); узкий экран складывает вертикально. Панели — макет (#2370).
        let result_md = if card.result.trim().is_empty() {
            "Итога ещё нет.".to_string()
        } else {
            card.result.clone()
        };
        if ui.available_width() >= 1000.0 {
            let total = ui.available_width();
            let left_w = (total * 0.66).floor();
            let right_w = total - left_w - 16.0;
            ui.horizontal_top(|ui| {
                ui.scope(|ui| {
                    ui.set_width(left_w);
                    self.section_panel(ui, "Итог", &result_md);
                });
                ui.add_space(16.0);
                ui.scope(|ui| {
                    ui.set_width(right_w);
                    self.card_params(ui, &card);
                });
            });
        } else {
            self.section_panel(ui, "Итог", &result_md);
            ui.add_space(4.0);
            self.card_params(ui, &card);
        }
        ui.add_space(12.0);
        ScrollArea::vertical()
            .id_salt("card-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.section_panel(ui, "Постановка", &card.statement.clone());
                self.card_comments(ui, &card);
            });
    }
}

/// Порядок вкладок комментариев по ролям (канон макета, #2370).
const TAB_KINDS: [&str; 8] = [
    "owner",
    "design",
    "developer",
    "tester",
    "analyst",
    "plan-reviewer",
    "code-quality-reviewer",
    "test-reviewer",
];

/// Подписи вкладок комментариев — формулировки макета Stitch.
fn tab_label(kind: &str) -> &'static str {
    match kind {
        "Все" => "Все",
        "owner" => "Коммуникация с юзером",
        "design" => "Системный дизайн",
        "developer" => "Разработка",
        "tester" => "Тестирование",
        "analyst" => "Аналитика",
        "plan-reviewer" | "code-quality-reviewer" | "test-reviewer" => "Ревью",
        "system" => "Система",
        "unknown" => "Легаси",
        _ => "Агент",
    }
}

/// Глиф и тинт актора для кружка комментария.
fn actor_glyph(kind: &str) -> (&'static str, egui::Color32) {
    match kind {
        "owner" => ("◆", theme::SKY),
        "developer" => ("■", theme::MINT),
        "design" => ("◆", theme::LAVENDER),
        "analyst" => ("▲", theme::SKY),
        "tester" => ("●", theme::MINT),
        "plan-reviewer" | "code-quality-reviewer" | "test-reviewer" => ("★", theme::LAVENDER),
        "system" => ("◷", theme::ERROR),
        _ => ("●", theme::TEXT_DIM),
    }
}

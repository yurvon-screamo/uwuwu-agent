//! Доска и карточка задачи (#1531 С7): рендер колонок и карточки.

use super::app::{group_of, stage_label, App, GROUPS};
use crate::api::TaskRow;
use crate::theme;
use egui::{RichText, ScrollArea};

/// Человеческая подпись статуса (#2373): сырые имена канона — машине.
pub(crate) fn status_label(s: &str) -> &str {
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

/// Пилюли карточки доски (#2370): короткие подписи макета (фича, баг,
/// средний, обычная) с его же цветами; пилюля стадии — только когда
/// слот есть: статус без слота не дублируем (колонка показывает группу).
fn card_pills(t: &TaskRow) -> Vec<(String, theme::Pill)> {
    let prio_raw = if t.priority.is_empty() {
        "medium"
    } else {
        &t.priority
    };
    let (plabel, ppill) = theme::priority_pill(prio_raw);
    let kind_raw = t.kind.as_deref().unwrap_or("feature");
    let (klabel, kpill) = theme::kind_pill(kind_raw);
    let cx_raw = if t.complexity.is_empty() {
        "regular"
    } else {
        &t.complexity
    };
    let (clabel, cpill) = theme::complexity_pill(cx_raw);
    let mut items = vec![
        (plabel.to_string(), ppill),
        (klabel.to_string(), kpill),
        (clabel.to_string(), cpill),
    ];
    if let Some(s) = &t.stage_slot {
        items.push((stage_label(s).to_string(), theme::pill(theme::SKY)));
    }
    items
}

/// Параметры рамки колонки доски (имя, соль скролла, режим, заполнение).
struct ColumnCfg<'a> {
    name: &'a str,
    salt: String,
    detail: bool,
    fill_height: bool,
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
                egui::Color32::from_rgba_unmultiplied(44, 24, 27, 195),
                theme::alpha(theme::ERROR, 170),
            )
        } else {
            (theme::alpha(theme::SURFACE, 195), theme::BORDER)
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
                                RichText::new(format!("#{}", t.number)).color(theme::TEXT_DIM),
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
                    crate::widgets::pill_pack(ui, max_w, card_pills(t));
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
        // Узкая (детальная) колонка: имя и контролы в две строки —
        // одна строка на ~130pt наезжает на соседей (ревью #2370).
        let narrow = col.available_width() < 190.0;
        let mut toggled = false;
        let render_toggle = |col: &mut egui::Ui| -> bool {
            if !toggle_point {
                return false;
            }
            let label = if detail {
                "Свернуть ⌄"
            } else {
                "Развернуть ↕"
            };
            let btn = egui::Button::new(RichText::new(label).color(theme::MINT).small())
                .fill(theme::alpha(theme::SURFACE_HIGH, 150))
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::ZERO);
            let resp = col.add(btn);
            let resp = resp.accessible_name(if detail {
                "Свернуть"
            } else {
                "Развернуть"
            });
            resp.clicked()
        };
        let chip = |col: &mut egui::Ui| {
            crate::widgets::count_chip(
                col,
                &count.to_string(),
                if danger {
                    theme::ERROR
                } else {
                    theme::TEXT_DIM
                },
            );
        };
        let name_label = |col: &mut egui::Ui| {
            col.label(
                RichText::new(if danger {
                    format!("● {name}")
                } else {
                    name.to_string()
                })
                .strong()
                .color(if danger { theme::ERROR } else { theme::TEXT }),
            );
        };
        if narrow {
            // Вертикально: имя переносом по ширине колонки, контролы ниже.
            name_label(col);
            col.horizontal(|col| {
                if render_toggle(col) {
                    toggled = true;
                }
                col.with_layout(egui::Layout::right_to_left(egui::Align::Center), |col| {
                    chip(col);
                });
            });
        } else {
            col.horizontal(|col| {
                name_label(col);
                col.with_layout(egui::Layout::right_to_left(egui::Align::Center), |col| {
                    chip(col);
                    if render_toggle(col) {
                        toggled = true;
                    }
                });
            });
        }
        toggled
    }

    /// Рамка колонки макета (#2370): полупрозрачная панель, у красной
    /// группы — красная рамка; внутри шапка, hairline и скролл карточек.
    fn column_frame(ui: &mut egui::Ui, cfg: ColumnCfg, rows: &[TaskRow]) -> (Option<i64>, bool) {
        let ColumnCfg {
            name,
            salt,
            detail,
            fill_height,
        } = cfg;
        let danger = name == "Требуется внимания";
        let (fill, stroke) = if danger {
            (
                egui::Color32::from_rgba_unmultiplied(26, 15, 17, 150),
                theme::alpha(theme::ERROR, 170),
            )
        } else {
            (theme::alpha(theme::SURFACE_LOW, 150), theme::BORDER)
        };
        let mut clicked: Option<i64> = None;
        let mut toggled = false;
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                toggled = Self::column_header(ui, name, rows.len(), detail);
                ui.separator();
                clicked = Self::column_cards(ui, salt, rows, fill_height);
            });
        (clicked, toggled)
    }

    /// Скролл карточек колонки; пустая колонка — «пусто» по центру
    /// (десктоп) или компактной строкой (мобильный стек).
    fn column_cards(
        ui: &mut egui::Ui,
        salt: String,
        rows: &[TaskRow],
        fill_height: bool,
    ) -> Option<i64> {
        let mut clicked: Option<i64> = None;
        ScrollArea::vertical()
            .id_salt(salt)
            // Мобильный стек: колонка по контенту, не на весь вьюпорт.
            .auto_shrink([!fill_height, !fill_height])
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.vertical_centered(|ui| {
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
        clicked
    }

    /// Детальный вид доски: горизонтальный скролл колонок минимальной
    /// ширины — вместо сжатия в кашу на узком экране.
    fn board_detail_scroll(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        let min_col_w = 175.0;
        ScrollArea::horizontal()
            .id_salt("board-detail-h")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for (ci, (name, rows)) in columns_data.iter().enumerate() {
                        let (c, t) = ui
                            .allocate_ui_with_layout(
                                egui::vec2(min_col_w, ui.available_height()),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    Self::column_frame(
                                        ui,
                                        ColumnCfg {
                                            name,
                                            salt: format!("board-col-{ci}"),
                                            detail,
                                            fill_height: true,
                                        },
                                        rows,
                                    )
                                },
                            )
                            .inner;
                        if let Some(n) = c {
                            clicked = Some(n);
                        }
                        toggle_detail |= t;
                        ui.add_space(8.0);
                    }
                });
            });
        (clicked, toggle_detail)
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
                            ColumnCfg {
                                name,
                                salt: format!("board-stack-{ci}"),
                                detail,
                                fill_height: false,
                            },
                            rows,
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
        if detail && (columns_data.len() as f32 * 175.0) > ui.available_width() {
            return self.board_detail_scroll(ui, columns_data, detail);
        }
        ui.columns(columns_data.len(), |cols| {
            for (ci, (name, rows)) in columns_data.iter().enumerate() {
                let col = &mut cols[ci];
                let (c, t) = Self::column_frame(
                    col,
                    ColumnCfg {
                        name,
                        salt: format!("board-col-{ci}"),
                        detail,
                        fill_height: true,
                    },
                    rows,
                );
                if let Some(n) = c {
                    clicked = Some(n);
                }
                toggle_detail |= t;
            }
        });
        (clicked, toggle_detail)
    }
}

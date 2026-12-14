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
        "Needs attention" => "Требует внимания",
        "Wait" => "Пауза",
        "Deleted" => "Удалена",
        _ => s,
    }
}

/// Пилюли карточки доски (#2370): короткие подписи (Фича, Баг,
/// Средний, Обычная — единый словарь с селектами, #2443) и его же
/// цвета; пилюля стадии — из серверного
/// слота, а когда его нет — из статуса (C2 #2425): эталон показывает
/// стадию на каждой карточке «В работе».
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
    } else if let Some(slot) = stage_slot_of(&t.status) {
        // C2 (#2421): серверный слот может отсутствовать у сидов и старых
        // строк — эталон показывает пилюлю стадии на каждой карточке
        // «В работе», выводим её из статуса.
        items.push((stage_label(slot).to_string(), theme::pill(theme::SKY)));
    }
    items
}

/// Слот стадии по статусу группы «В работе» (пилюля макета, C2 #2421).
fn stage_slot_of(status: &str) -> Option<&'static str> {
    match status {
        "Design" => Some("design"),
        "Plan review" => Some("plan-review"),
        "In Progress" => Some("dev"),
        "Result review" => Some("result-review"),
        "Testing" => Some("test"),
        "Testing review" => Some("test-review"),
        _ => None,
    }
}

/// Параметры рамки колонки доски (имя, соль скролла, режим, заполнение).
struct ColumnCfg<'a> {
    name: &'a str,
    salt: String,
    detail: bool,
    fill_height: bool,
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
                    // Подколонка детали — подпись стадии макета
                    // («Проработка плана», «Разработка»), не сырое имя
                    // статуса (C5 #2425): эталон board_expanded называет
                    // стадии так, а status_label дал бы «В работе» —
                    // имя самой группы, и кнопка сворачивания наехала
                    // бы на вторую колонку.
                    stage_slot_of(st)
                        .map(stage_label)
                        .unwrap_or_else(|| status_label(st))
                        .to_string(),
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
                // Поля доски макета (#2370): колонки не упираются в края экрана.
                // Тоггл детализации — отдельной строкой над доской (#2443):
                // раньше кнопка жила в заголовке одной колонки и читалась
                // как локальный фильтр, хотя перестраивает всю сетку.
                let (c, t) = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 0))
                    .show(ui, |ui| {
                        let mut toolbar_toggle = false;
                        ui.horizontal(|ui| {
                            let (label, name) = if detail {
                                ("Свернуть этапы ⌄", "Свернуть")
                            } else {
                                ("Развернуть этапы ↕", "Развернуть")
                            };
                            let btn =
                                egui::Button::new(RichText::new(label).color(theme::MINT).small())
                                    .fill(theme::alpha(theme::SURFACE_HIGH, 150))
                                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                    .corner_radius(egui::CornerRadius::same(4));
                            if ui.add(btn).accessible_name(name).clicked() {
                                toolbar_toggle = true;
                            }
                        });
                        ui.add_space(8.0);
                        let (c, t) = self.board_columns(ui, &columns_data, detail);
                        (c, t || toolbar_toggle)
                    })
                    .inner;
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
                // Оттенок колонки внимания — к эталонному (28,30,35):
                // краснит рамкой, а не заливкой (A4 #2425).
                egui::Color32::from_rgba_unmultiplied(34, 28, 30, 195),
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
                    // Номер — кликабельная ссылка (#2368) своей строкой НАД
                    // заголовком (#2397-overflow-4): в horizontal_wrapped
                    // при узкой колонке строки заголовка уезжали за рамку
                    // влево (питч-репро 1200px); вертикальный стек даёт
                    // заголовку всю ширину карточки и честный Wrap.
                    {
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
                        // wrap_label + soft_breaks (#2397-overflow): длинные токены
                        // заголовка рвутся внутри карточки, не за её край.
                        crate::widgets::wrap_label(
                            ui,
                            RichText::new(crate::widgets::soft_breaks(&t.title)),
                        );
                    }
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
                egui::CornerRadius::same(4),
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
                    // Hover-рельса карточки: полоса 3px, радиус не применим.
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
    fn column_header(col: &mut egui::Ui, name: &str, count: usize, _detail: bool) -> bool {
        // Одна строка всегда (#2443): счётчик закреплён справа сверху и
        // не «прыгает» на вторую строку за длинным именем; имя при этом
        // ограничено шириной с вычетом счётчика и переносится само.
        // Тоггл детализации живёт над доской (board_view), не здесь.
        let danger = name == "Требует внимания";
        let title = if danger {
            format!("● {name}")
        } else {
            name.to_string()
        };
        // Ширина счётчика: цифра моношириной 12pt + поля пилюли (~6×2).
        let chip_w = 14.0 + 8.0 * count.to_string().len() as f32;
        let title_w = (col.available_width() - chip_w - 8.0).max(60.0);
        // Grid, а не horizontal со scope (#2443, доказано снимком
        // board-detail): scope с set_max_width внутри horizontal_top
        // растягивал счётчик-пилюлю на весь рост колонки. Ячейка Grid
        // с set_max_width враппит заголовок честно (прецедент params_pr).
        egui::Grid::new(("column_header", name))
            .num_columns(2)
            .spacing([8.0, 0.0])
            .show(col, |col| {
                col.scope(|col| {
                    // set_width (не max): ячейка занимает title_w целиком,
                    // и чип счётчика встаёт у правого края колонки, а не
                    // сразу за коротким именем (ревью #2443 L2).
                    col.set_width(title_w);
                    let resp = col.add(
                        egui::Label::new(RichText::new(title).strong().color(if danger {
                            theme::ERROR
                        } else {
                            theme::TEXT
                        }))
                        .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                    if danger {
                        resp.on_hover_text(name);
                    }
                });
                crate::widgets::count_chip(
                    col,
                    &count.to_string(),
                    if danger {
                        theme::ERROR
                    } else {
                        theme::TEXT_DIM
                    },
                );
                col.end_row();
            });
        false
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
        let danger = name == "Требует внимания";
        let (fill, stroke) = if danger {
            (
                egui::Color32::from_rgba_unmultiplied(28, 24, 26, 140),
                theme::alpha(theme::ERROR, 170),
            )
        } else {
            (
                theme::alpha(theme::SURFACE_LOW, 110),
                theme::alpha(theme::BORDER, 180),
            )
        };
        let mut clicked: Option<i64> = None;
        let mut toggled = false;
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                toggled = Self::column_header(ui, name, rows.len(), detail);
                ui.separator();
                clicked = Self::column_cards(ui, salt, rows, fill_height);
            });
        (clicked, toggled)
    }

    /// Скролл карточек колонки; пустая колонка — без лейбла (C3 #2421,
    /// эталон пустые колонки оставляет чистыми).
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
                if rows.is_empty() && fill_height {
                    // Пустая высокая колонка (#2443): приглушённая метка
                    // вверху, чтобы туннель не читался как сломанный рендер.
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Пусто")
                            .small()
                            .color(theme::alpha(theme::TEXT_DIM, 160)),
                    );
                }
                if rows.is_empty() && !fill_height {
                    // Пустая колонка мобильного стека — компактный отступ
                    // вместо лейбла по центру (C3 #2421: эталон пустые
                    // колонки оставляет чистыми).
                    ui.add_space(16.0);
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
        let min_col_w = 205.0;
        // Полоса видна в покое (#2443, ревью C1): одного AlwaysVisible
        // мало — floating-стиль egui рисует ручку с dormant-альфой 0.
        // Сплошная (не floating) полоса всегда непрозрачна.
        ui.scope(|ui| {
            let st = ui.style_mut();
            st.spacing.scroll.floating = false;
            st.spacing.scroll.bar_width = 10.0;
            ScrollArea::horizontal()
                .id_salt("board-detail-h")
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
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
        });
        (clicked, toggle_detail)
    }

    /// Одна колонка вертикального стека доски (узкий/планшетный экран):
    /// рамка колонки + отступ стека. Единая точка обеих веток стека —
    /// телефонной и двухколоночной (ревью #2425: тела циклов не двоить).
    fn stack_column(
        &mut self,
        ui: &mut egui::Ui,
        ci: usize,
        name: &str,
        rows: &[TaskRow],
        detail: bool,
    ) -> (Option<i64>, bool) {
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
        ui.add_space(12.0);
        (c, t)
    }

    /// Колонки доски: заголовки и карточки; возвращает (кликнутую, тоггл детализации).
    fn board_columns(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        // Узкий экран (#2368): колонки сжимаются до букв на строку —
        // группы идут вертикальным стеком на всю ширину. Планшетная зона
        // (C4 #2421, эталон board_tablet): две колонки сеткой вместо
        // одного стека; телефонная (<560) остаётся одним стеком.
        if ui.available_width() < 900.0 {
            return self.board_stack(ui, columns_data, detail);
        }
        if detail && (columns_data.len() as f32 * 205.0) > ui.available_width() {
            return self.board_detail_scroll(ui, columns_data, detail);
        }
        Self::board_wide(ui, columns_data, detail)
    }

    /// Вертикальный стек доски: две колонки сеткой на планшете, один
    /// столбец на телефоне; тело цикла — общий `stack_column`.
    fn board_stack(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        let two_col = ui.available_width() >= 560.0;
        ScrollArea::vertical()
            .id_salt("board-stack")
            .show(ui, |ui| {
                if two_col {
                    ui.columns(2, |cols| {
                        for (ci, (name, rows)) in columns_data.iter().enumerate() {
                            let res = self.stack_column(&mut cols[ci % 2], ci, name, rows, detail);
                            Self::absorb(&mut clicked, &mut toggle_detail, res);
                        }
                    });
                } else {
                    for (ci, (name, rows)) in columns_data.iter().enumerate() {
                        let res = self.stack_column(ui, ci, name, rows, detail);
                        Self::absorb(&mut clicked, &mut toggle_detail, res);
                    }
                }
            });
        (clicked, toggle_detail)
    }

    /// Широкая сетка доски: колонка на группу, во всю высоту.
    fn board_wide(
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        ui.columns(columns_data.len(), |cols| {
            for (ci, (name, rows)) in columns_data.iter().enumerate() {
                let res = Self::column_frame(
                    &mut cols[ci],
                    ColumnCfg {
                        name,
                        salt: format!("board-col-{ci}"),
                        detail,
                        fill_height: true,
                    },
                    rows,
                );
                Self::absorb(&mut clicked, &mut toggle_detail, res);
            }
        });
        (clicked, toggle_detail)
    }

    /// Слияние результата одной колонки в общий исход стека/сетки.
    fn absorb(clicked: &mut Option<i64>, toggle_detail: &mut bool, res: (Option<i64>, bool)) {
        if let Some(n) = res.0 {
            *clicked = Some(n);
        }
        *toggle_detail |= res.1;
    }
}

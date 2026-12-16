//! Доска и карточка задачи (#1531 С7): рендер колонок и карточки.

use super::app::{group_of, stage_label, App, GROUPS};
use crate::api::TaskRow;
use crate::theme;
use egui::{RichText, ScrollArea};

/// Плотный ритм мета-блока карточки эталона (#2551-ревью High) — вне
/// лестницы отступов: воздух под пилюлью типа и поля строки этапа.
const CARD_TAG_GAP: f32 = 5.0;
const CARD_STAGE_PAD: f32 = 3.0;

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

/// Строчная первая буква подписи таблицы свойств карточки
/// («Высокий» → «высокий», S5 #2508).
fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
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
    /// Шапка несёт переключатель этапов (S5 #2508): группа «В работе»
    /// в обычном виде, первая подколонка — в детальном.
    work_toggle: bool,
    /// Ширина колонки ДО рамки колонки, замеренная вызывающим
    /// (#2551-ревью раунд 3): карточка обязана влезать в колонку
    /// целиком, замер внутри скролла врал на второй колонке стека.
    card_col_w: f32,
}

/// Воздух между шапкой приложения и колонками доски (p-4 эталона
/// board_empty): доска плотнее страниц чтения, но не липнет к шапке.
const BOARD_PAD_TOP: i8 = 16;

/// Позиция колонки с переключателем этапов в данных доски.
fn work_toggle_at(columns_data: &[(String, Vec<TaskRow>)], ci: usize, detail: bool) -> bool {
    if detail {
        columns_data[ci].0 == stage_label("design")
    } else {
        columns_data[ci].0 == "В работе"
    }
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
                // Доска — во всю ширину окна (канбан, не колонка чтения),
                // но на общих направляющих: боковое поле — как у страницы
                // и шапки ([`crate::page::gutter`]), над колонками —
                // воздух p-4 эталона board. Тоггл детализации живёт в
                // шапке колонки «В работе» (S5 #2508) — отдельной полосы
                // над доской нет.
                let (c, t) = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(
                        crate::page::gutter(ui.available_width()) as i8,
                        BOARD_PAD_TOP,
                    ))
                    .show(ui, |ui| self.board_columns(ui, &columns_data, detail))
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
    /// `col_w` — ширина колонки, замеренная вызывающим ДО скролла:
    /// внутри ScrollArea available_width ненадёжен (карточка
    /// «Требует внимания» уезжала за край сетки на 700px, #2551 S3).
    fn board_card(ui: &mut egui::Ui, t: &TaskRow, in_detail: bool, col_w: f32) -> bool {
        // Ширина карточки = ширина колонки минус рамка, поля и
        // жёлоб между колонками (#2551 S3): прежде рамка карточки
        // «Требует внимания» на 700px уходила за правый край сетки
        // и налезала на соседнюю колонку. Без явного ограничения
        // Frame также растягивается по самому длинному слову (#2368).
        let max_w = (col_w - 40.0).max(40.0);
        let mut num_clicked = false;
        // Карточка макета (#2370): полупрозрачная поверхность поверх
        // атмосферы; в «Требует внимания» — красноватые тон и рамка.
        let danger = t.status == "Needs attention";
        let (fill, stroke_c) = if danger {
            // Карточка «Требует внимания» эталона (#2654 S3, JS
            // renderTaskCard): border-error/40 + bg-error/[0.04]
            // — нейтральный фон с тонкой красной рамкой; прежние
            // 64/190 заливали карточку бордовым (#2531 тонировка
            // оказалась плотнее контракта эталона).
            (
                theme::alpha(theme::ERROR, 10),
                theme::alpha(theme::ERROR, 102),
            )
        } else {
            (theme::SURFACE, theme::BORDER)
        };
        let resp = egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke_c))
            .inner_margin(theme::inset_all(theme::SPACE_10))
            .show(ui, |ui| {
                // Frame по умолчанию top_down_justified: Label наследует
                // justify=true и растягивает строки на всю ширину (#2368).
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    // Вертикальный ритм карточки эталона: интервал стека
                    // egui (~8) раздувал строки меты; отступы ниже —
                    // явными add_space по местам (#2551-ревью High).
                    ui.style_mut().spacing.item_spacing.y = 0.0;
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
                    // Верхняя строка (S5 #2508): #ID слева, капс типа
                    // справа plain-цветом без рамки.
                    {
                        let kind_raw = t.kind.as_deref().unwrap_or("feature");
                        let (klabel, kpill) = theme::kind_pill(kind_raw);
                        ui.horizontal(|ui| {
                            let num = ui.add(
                                egui::Label::new(
                                    RichText::new(format!("#{}", t.number)).color(theme::TEXT_DIM),
                                )
                                .sense(egui::Sense::click()),
                            );
                            if num.clicked() {
                                num_clicked = true;
                            }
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
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(klabel.to_uppercase())
                                            .small()
                                            .color(kpill.fg),
                                    );
                                },
                            );
                        });
                        ui.add_space(CARD_TAG_GAP);
                        // wrap_label + soft_breaks (#2397-overflow): длинные токены
                        // заголовка рвутся внутри карточки, не за её край.
                        crate::widgets::wrap_label(
                            ui,
                            RichText::new(crate::widgets::soft_breaks(&t.title)),
                        );
                    }
                    // Строка этапа синим под заголовком — только в
                    // свёрнутой колонке (#2531 S3): в detail заголовок
                    // подколонки и есть стадия, дубль убран.
                    let stage = if in_detail {
                        None
                    } else {
                        t.stage_slot
                            .as_deref()
                            .map(stage_label)
                            .or_else(|| stage_slot_of(&t.status).map(stage_label))
                    };
                    // Мета-блок плотным ритмом эталона (#2551-ревью High):
                    // шаг строк Приоритет/Сложность — высота строки
                    // ~11px текста без межстрочного интервала стека.
                    let prio_raw = if t.priority.is_empty() {
                        "medium"
                    } else {
                        &t.priority
                    };
                    let (plabel, ppill) = theme::priority_pill(prio_raw);
                    let cx_raw = if t.complexity.is_empty() {
                        "regular"
                    } else {
                        &t.complexity
                    };
                    let (clabel, _) = theme::complexity_pill(cx_raw);
                    if let Some(stage) = stage {
                        ui.add_space(CARD_STAGE_PAD);
                        ui.label(RichText::new(stage).size(theme::TEXT_11).color(theme::SKY));
                        ui.add_space(CARD_STAGE_PAD);
                    }
                    // Мета-блок эталона (#2654 S3): mt-2.5 + линия
                    // border-t + pt-2 перед строками; значения —
                    // font-medium текущего текста (приоритет: high —
                    // error, low — приглушённый, средний — обычный;
                    // цветной точки перед значением в JS-шаблоне нет,
                    // priorityDotClass не рендерится).
                    ui.add_space(theme::SPACE_10);
                    ui.separator();
                    ui.add_space(theme::SPACE_8);
                    let prio_color = match prio_raw {
                        "high" => theme::ERROR,
                        "low" => theme::TEXT_DIM,
                        _ => theme::TEXT,
                    };
                    let _ = ppill;
                    // Мета-строки аллокациями точной высоты эталона
                    // (#2551-ревью High): шаг 15px без интервалов стека.
                    let meta_row = |ui: &mut egui::Ui,
                                    label: &str,
                                    value: &str,
                                    value_color: egui::Color32| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(max_w, 15.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new(label)
                                        .size(theme::TEXT_11)
                                        .color(theme::TEXT_DIM),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(theme::medium(value, theme::TEXT_11, value_color));
                                    },
                                );
                            },
                        );
                    };
                    meta_row(ui, "Приоритет", &lower_first(plabel), prio_color);
                    meta_row(ui, "Сложность", &lower_first(clabel), theme::TEXT);
                });
            })
            .response;
        // Hover-подсветка карточки: осветление + общий cyber-ореол
        // макета (#2531 S1-ревью: единый хелпер для всех списков).
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id, resp.hovered(), 0.15);
        if hover_t > 0.01 {
            ui.painter().rect(
                resp.rect,
                egui::CornerRadius::same(theme::RADIUS_CONTAINER),
                egui::Color32::from_rgba_unmultiplied(30, 35, 39, (28.0 * hover_t) as u8),
                egui::Stroke::NONE,
                egui::StrokeKind::Inside,
            );
        }
        crate::widgets::cyber_hover(ui, resp.rect, resp.id, resp.hovered());
        let frame_clicked = resp.clicked();
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        num_clicked || frame_clicked
    }

    /// Заголовок колонки доски (S5 #2508): имя, счётчик plain-числом
    /// справа; на «В работе» (а в детальном виде — на первой её
    /// подколонке) переключатель этапов вместо счётчика/рядом.
    /// Возвращает true по клику переключателя.
    fn column_header(col: &mut egui::Ui, cfg: &ColumnCfg, count: usize) -> bool {
        let name = cfg.name;
        let detail = cfg.detail;
        let work_toggle = cfg.work_toggle;
        // Ширина внутри маржи фрейма колонки — от явной ширины конфига.
        let content_w = (cfg.card_col_w - 20.0).max(60.0);
        // Шапка колонки (#2531 S3): имя + бейдж «N ⇕»/«Свернуть ×»
        // инлайн, счётчик plain справа (Grid — урок #2443: scope в
        // horizontal растягивал счётчик на весь рост колонки).
        // Красная точка опасности — 6px кружком пейтером; заголовок
        // опасности не режется многоточием: кегль по замеру ширины
        // ячейки (принятая дельта узкой колонки — см. тело #2551).
        let danger = name == "Требует внимания";
        let mut toggled = false;
        // Ширина ячейки заголовка явная (урок #2443): считается ДО
        // Grid (внутри ячейки Grid уже урезал колонку по слову).
        // Резерв под счётчик: длинному заголовку опасности оставляем
        // больше ширины (пин одной строки #2531 на 1200px), прочие
        // колонки не расширяем — иначе детальный скролл уводил
        // карточки из кликабельной зоны (#2551-ревью).
        let reserve = if name == "Требует внимания" {
            20.0
        } else {
            34.0
        };
        let title_w = (content_w - reserve).max(60.0);
        egui::Grid::new(("column_header", name))
            .num_columns(2)
            .spacing([8.0, 0.0])
            .show(col, |col| {
                col.scope(|col| {
                    col.set_width(title_w);
                    col.horizontal(|col| {
                        if danger {
                            let (rect, _) = col
                                .allocate_exact_size(egui::vec2(6.0, 14.0), egui::Sense::hover());
                            col.painter()
                                .circle_filled(rect.center(), 3.0, theme::ERROR);
                        }
                        let title_color = if danger { theme::ERROR } else { theme::TEXT };
                        // Кегль заголовка по замеру ширины (#2551-ревью Low):
                        // 14px где влезает в ячейку, уже — пропорционально
                        // уже только на узкой колонке; обрезки/переноса нет.
                        let title_size = {
                            let avail = title_w
                                - if danger { 14.0 } else { 0.0 }
                                - if work_toggle { 76.0 } else { 0.0 };
                            let w14 = col.ctx().fonts_mut(|f| {
                                f.layout_no_wrap(
                                    name.to_string(),
                                    egui::FontId::new(
                                        theme::TEXT_14,
                                        egui::FontFamily::Name(theme::HEADING_FAMILY.into()),
                                    ),
                                    egui::Color32::WHITE,
                                )
                                .size()
                                .x
                            });
                            if w14 > avail && w14 > 0.0 {
                                (14.0 * avail / w14).max(10.0)
                            } else {
                                14.0
                            }
                        };
                        col.add(
                            egui::Label::new(theme::heading(name, title_size, title_color))
                                .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                        if work_toggle {
                            // Кнопка раскрытия эталона (#2654 S3):
                            // px-1.5 py-0.5, текст + шеврон-иконка
                            // (Material unfold_*), в линии заголовка;
                            // прежний текст «Свернуть ×» и высота
                            // штатной кнопки выбивались из строки.
                            let (label, accessible) = if detail {
                                ("Свернуть".to_string(), "Свернуть этапы")
                            } else {
                                (count.to_string(), "Развернуть этапы")
                            };
                            let mut atoms = egui::Atoms::new(());
                            atoms.push_right(
                                RichText::new(label)
                                    .monospace()
                                    .size(theme::TEXT_11)
                                    .color(theme::TEXT_DIM),
                            );
                            atoms.push_right(egui::Atom::paint(
                                egui::vec2(13.0, 13.0),
                                move |ui, args| {
                                    let c = args.rect.center();
                                    let w = 4.0;
                                    let h = 2.6;
                                    let stroke = egui::Stroke::new(1.2, args.fallback_text_color);
                                    // detail: шеврон вверх (свернуть),
                                    // иначе вниз (развернуть этапы).
                                    let dir = if detail { 1.0 } else { -1.0 };
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x - w, c.y + dir * h),
                                            egui::pos2(c.x, c.y - dir * h),
                                        ],
                                        stroke,
                                    );
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(c.x, c.y - dir * h),
                                            egui::pos2(c.x + w, c.y + dir * h),
                                        ],
                                        stroke,
                                    );
                                },
                            ));
                            let btn = egui::Button::new(atoms)
                                .fill(theme::SURFACE)
                                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                                .gap(theme::SPACE_2);
                            col.scope(|col| {
                                col.style_mut().spacing.button_padding = egui::vec2(6.0, 2.0);
                                if col.add(btn).accessible_name(accessible).clicked() {
                                    toggled = true;
                                }
                            });
                        }
                    });
                });
                col.label(RichText::new(count.to_string()).color(if danger {
                    theme::ERROR
                } else {
                    theme::TEXT_DIM
                }));
                col.end_row();
            });
        toggled
    }

    /// Колонка доски без полной рамки (S5 #2508): шапка с нижней
    /// линией (красная у «Требует внимания»), карточки скроллом ниже.
    fn column_frame(ui: &mut egui::Ui, cfg: ColumnCfg, rows: &[TaskRow]) -> (Option<i64>, bool) {
        let ColumnCfg {
            name, card_col_w, ..
        } = &cfg;
        let name = *name;
        let card_col_w = *card_col_w;
        let danger = name == "Требует внимания";
        let mut clicked: Option<i64> = None;
        let mut toggled = false;
        egui::Frame::new()
            .inner_margin(theme::inset_all(theme::SPACE_10))
            .show(ui, |ui| {
                toggled = Self::column_header(ui, &cfg, rows.len());
                ui.add_space(theme::SPACE_6);
                // Нижняя линия шапки — в ширину карточки колонки
                // (#2654 S3): прежде линия на 20pt шире карточки
                // торчала справа на планшете.
                let (line_rect, _) = ui.allocate_exact_size(
                    egui::vec2((card_col_w - 40.0).max(60.0), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(line_rect.left(), line_rect.center().y),
                        egui::pos2(line_rect.right(), line_rect.center().y),
                    ],
                    egui::Stroke::new(
                        1.0,
                        if danger {
                            theme::alpha(theme::ERROR, 170)
                        } else {
                            theme::alpha(theme::BORDER, 180)
                        },
                    ),
                );
                ui.add_space(theme::SPACE_8);
                clicked = Self::column_cards(ui, &cfg, rows);
            });
        (clicked, toggled)
    }

    /// Скролл карточек колонки; пустая колонка — без лейбла (C3 #2421,
    /// эталон пустые колонки оставляет чистыми).
    fn column_cards(ui: &mut egui::Ui, cfg: &ColumnCfg, rows: &[TaskRow]) -> Option<i64> {
        let salt = cfg.salt.clone();
        let fill_height = cfg.fill_height;
        let in_detail = cfg.detail;
        let card_col_w = cfg.card_col_w;
        let mut clicked: Option<i64> = None;
        // Ширина от вызывающего (причина в board_card, #2551 S3):
        // внутри скролла available_width второй колонки стека врёт.
        let col_w = (card_col_w - 20.0).max(60.0);
        // Вертикальные скроллы колонок — общий стиль темы (толщина и
        // цвет ручки — токены theme::apply).
        ui.scope(|ui| {
            ScrollArea::vertical()
                .id_salt(salt)
                // Мобильный стек: колонка по контенту, не на весь вьюпорт.
                .auto_shrink([!fill_height, !fill_height])
                .show(ui, |ui| {
                    ui.set_width(col_w);
                    if rows.is_empty() && fill_height {
                        // Пустая высокая колонка (#2443): приглушённая метка
                        // вверху, чтобы туннель не читался как сломанный рендер.
                        ui.add_space(theme::SPACE_10);
                        ui.label(
                            RichText::new("пусто")
                                .small()
                                .color(theme::alpha(theme::TEXT_DIM, 160)),
                        );
                    }
                    if rows.is_empty() && !fill_height {
                        // Пустая колонка мобильного стека — компактный отступ
                        // вместо лейбла по центру (C3 #2421: эталон пустые
                        // колонки оставляет чистыми).
                        ui.add_space(theme::SPACE_16);
                    }
                    for t in rows {
                        if Self::board_card(ui, t, in_detail, col_w) {
                            clicked = Some(t.number);
                        }
                        ui.add_space(theme::SPACE_8);
                    }
                });
        });
        clicked
    }

    /// Детальный вид доски / мобильная карусель (S5 #2508):
    /// горизонтальный скролл колонок заданной ширины — следующая
    /// колонка выглядывает из-под края на мобильной ширине.
    fn board_detail_scroll(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
        min_col_w: f32,
    ) -> (Option<i64>, bool) {
        let mut clicked: Option<i64> = None;
        let mut toggle_detail = false;
        // Полоса — floating по умолчанию (#2654 S3): в покое её не
        // видно, как в эталоне; прежняя сплошная AlwaysVisible
        // рисовала толстую линию внизу доски/мобильной карусели.
        ui.scope(|ui| {
            ScrollArea::horizontal()
                .id_salt("board-detail-h")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        for (ci, (name, rows)) in columns_data.iter().enumerate() {
                            // Первая подколонка детали шире (#2531 S3):
                            // заголовок + бейдж «Свернуть ×» в одну строку;
                            // прочие колонки 205 — «Разработка» в кадре.
                            let col_w = if detail && name == stage_label("design") {
                                252.0
                            } else if detail {
                                180.0
                            } else {
                                min_col_w
                            };
                            let (c, t) = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(col_w, ui.available_height()),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        Self::column_frame(
                                            ui,
                                            ColumnCfg {
                                                name,
                                                salt: format!("board-col-{ci}"),
                                                detail,
                                                fill_height: true,
                                                card_col_w: col_w,
                                                work_toggle: work_toggle_at(
                                                    columns_data,
                                                    ci,
                                                    detail,
                                                ),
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
                            ui.add_space(theme::SPACE_8);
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
        // Ширина ячейки — замером в Ui колонки (не внутри рамки и не
        // в скролле: те замеры врали на второй колонке стека) минус
        // межколоночный интервал: columns() отдаёт Ui ширину с ним.
        let card_col_w = (ui.available_width() - ui.spacing().item_spacing.x).max(60.0);
        let (c, t) = Self::column_frame(
            ui,
            ColumnCfg {
                name,
                salt: format!("board-stack-{ci}"),
                detail,
                fill_height: false,
                card_col_w,
                work_toggle: (name == "В работе" && !detail)
                    || (detail && name == stage_label("design")),
            },
            rows,
        );
        ui.add_space(theme::SPACE_12);
        (c, t)
    }

    /// Колонки доски: заголовки и карточки; возвращает (кликнутую, тоггл детализации).
    fn board_columns(
        &mut self,
        ui: &mut egui::Ui,
        columns_data: &[(String, Vec<TaskRow>)],
        detail: bool,
    ) -> (Option<i64>, bool) {
        // Телефонная ширина (S5 #2508): горизонтальная карусель
        // колонок — следующая выглядывает из-под края. Планшетная зона
        // (C4 #2421, эталон board_tablet): две колонки сеткой стеком.
        // Ультра-узкий экран board-300 (#2531 S3): вертикальный стек
        // колонок на всю ширину; 340..560 — карусель board-mobile.
        if ui.available_width() < crate::page::BP_TINY {
            return self.board_stack(ui, columns_data, detail);
        }
        if ui.available_width() < crate::page::BP_BOARD {
            let col_w = (ui.available_width() * 0.85).clamp(140.0, 340.0);
            return self.board_detail_scroll(ui, columns_data, detail, col_w);
        }
        if ui.available_width() < crate::page::BP_DESKTOP {
            return self.board_stack(ui, columns_data, detail);
        }
        if detail && (columns_data.len() as f32 * 205.0 + 47.0) > ui.available_width() {
            return self.board_detail_scroll(ui, columns_data, detail, 205.0);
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
        let two_col = ui.available_width() >= crate::page::BP_BOARD;
        ScrollArea::vertical()
            .id_salt("board-stack")
            .show(ui, |ui| {
                if two_col {
                    // Поток эталона board_tablet (#2654 S3): CSS
                    // columns-2 — группы идут подряд вниз по первой
                    // колонке, далее второй, без выравнивания рядов
                    // и пустых дыр прежней сетки ui.columns(2).
                    // Деление пополам по числу групп — баланс потока.
                    let half = columns_data.len().div_ceil(2);
                    let col_w = ((ui.available_width() - theme::SPACE_8) / 2.0).max(120.0);
                    ui.horizontal_top(|ui| {
                        for (pi, part) in [&columns_data[..half], &columns_data[half..]]
                            .iter()
                            .enumerate()
                        {
                            let first_ci = pi * half;
                            let res = ui
                                .vertical(|ui| {
                                    ui.set_width(col_w);
                                    let mut acc = (None, false);
                                    for (off, (name, rows)) in part.iter().enumerate() {
                                        let r = self.stack_column(
                                            ui,
                                            first_ci + off,
                                            name,
                                            rows,
                                            detail,
                                        );
                                        Self::absorb(&mut acc.0, &mut acc.1, r);
                                    }
                                    acc
                                })
                                .inner;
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
                let col_w = cols[ci].available_width();
                let res = Self::column_frame(
                    &mut cols[ci],
                    ColumnCfg {
                        name,
                        salt: format!("board-col-{ci}"),
                        detail,
                        fill_height: true,
                        card_col_w: col_w,
                        work_toggle: work_toggle_at(columns_data, ci, detail),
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

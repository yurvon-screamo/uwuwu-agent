//! Карточка задачи (#2370): действия по статусу, параметры, панели тела.
//! Комментарии живут в `comments` (выделено по объёму в ревью #2370).

use super::app::{
    App, ReasonModal, COMPLEXITY_OPTIONS, DEPTH_OPTIONS, KIND_OPTIONS, PRIORITY_OPTIONS,
};
use crate::app_board::status_label;
use crate::theme;
use egui::RichText;

/// Параметры enum-строки «Параметров» (подпись, соль, поле PATCH, опции).
struct EnumParamCfg<'a> {
    label_id: egui::Id,
    id: &'a str,
    field: &'a str,
    opts: &'a [(&'a str, &'a str)],
}

impl App {
    fn close_button(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard, filled: bool) {
        // #2608: залитое «Закрыть» — только когда домен называет его
        // primary (UserReview); иначе прежняя контурная кнопка.
        let clicked = if filled {
            crate::widgets::primary_button(ui, "◎  Закрыть")
        } else {
            crate::widgets::danger_button(ui, "◎  Закрыть", Some("Закрыть"))
        };
        if clicked {
            // #2587: пустая pre-dev строка (нет Branch, нет PR-ячейки,
            // пуст результат) молча в Done не закроется — гард #2497
            // отказывает с рецептом «Close with a reason», а путь без
            // причины из UI отсутствовал: сначала модалка причины,
            // потом POST /close с ней. Непустым строкам — сразу (#2373).
            let empty_row = card.branch.as_deref().is_none_or(|b| b.trim().is_empty())
                && card.pr.as_deref().is_none_or(|p| p.trim().is_empty())
                && card.result.trim().is_empty();
            if empty_row {
                self.reason_modal = ReasonModal {
                    attach: Default::default(),
                    open: true,
                    action: "close".into(),
                    number: card.number,
                    reason: String::new(),
                    target: String::new(),
                };
            } else {
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    format!("/api/tasks/{}/close", card.number),
                    serde_json::json!({ "reason": "" }),
                );
            }
        }
    }

    fn reopen_modal(&mut self, card: &crate::api::TaskCard) {
        self.reason_modal = ReasonModal {
            attach: Default::default(),
            open: true,
            action: "reopen".into(),
            number: card.number,
            reason: String::new(),
            target: String::new(),
        };
    }

    /// Кнопка удаления/восстановления шапки: обработчик один для
    /// обеих раскладок `card_header` (справа RTL и обычный поток).
    fn header_delete(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        if card.status != "Deleted"
            && crate::widgets::text_button(
                ui,
                RichText::new("Удалить").color(theme::alpha(theme::ERROR, 200)),
            )
        {
            self.reason_modal = ReasonModal {
                attach: Default::default(),
                open: true,
                action: "delete".into(),
                number: card.number,
                reason: String::new(),
                target: String::new(),
            };
        }
        if card.status == "Deleted"
            && crate::widgets::text_button(ui, RichText::new("Восстановить").color(theme::MINT))
        {
            self.api.spawn_send(
                self.tx(),
                "POST".into(),
                format!("/api/tasks/{}/restore", card.number),
                serde_json::json!({}),
            );
        }
    }

    /// Статусное главное действие шапки (#2373, канон домена): каждая
    /// легальная следующая стадия — кнопка; невозможных кнопок нет.
    /// Из Needs attention — только в стадию-источник и через причину.
    /// Возвращает true — показать «Закрыть» (список владельца).
    /// «Закрыть» виден для этих статусов (список владельца #2373):
    /// чистый предикат — рендер порядка L2R в card_context_bar.
    fn show_close(card: &crate::api::TaskCard) -> bool {
        status_of(&card.status).is_some_and(uwuwu_domain::Status::can_close)
    }

    /// Залито ли «Закрыть» по доменному акценту (#2608).
    fn close_filled(card: &crate::api::TaskCard) -> bool {
        let Some(from) = status_of(&card.status) else {
            return false;
        };
        let depth = Self::depth_of(card);
        uwuwu_domain::Status::primary_action(from, card.direct, depth, prev_of(card))
            == Some(uwuwu_domain::PrimaryAction::Close)
    }

    fn depth_of(card: &crate::api::TaskCard) -> uwuwu_domain::Depth {
        uwuwu_domain::Depth::from_name(&card.depth).unwrap_or(uwuwu_domain::Depth::Full)
    }

    fn status_primary(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        use uwuwu_domain::{PrimaryAction, Status};
        let Some(from) = status_of(&card.status) else {
            return;
        };
        let depth = Self::depth_of(card);
        let prev = prev_of(card);
        let primary = Status::primary_action(from, card.direct, depth, prev);
        // NA без prev (#2409): одна залитая кнопка — пикер стадии
        // внутри модалки причины (ResumePicker, #2608).
        if from == Status::NeedsAttention && prev.is_none() {
            if crate::widgets::primary_button(ui, "В работу") {
                self.reason_modal = ReasonModal {
                    attach: Default::default(),
                    open: true,
                    action: "status:".into(),
                    number: card.number,
                    reason: String::new(),
                    target: String::new(),
                };
            }
            return;
        }
        for to in transition_targets(card) {
            let name = uwuwu_domain::Status::name(to);
            let label = status_label(name);
            let filled = primary == Some(PrimaryAction::GoTo(to));
            let clicked = if filled {
                crate::widgets::primary_button(ui, label)
            } else {
                crate::widgets::ghost_button(ui, label)
            };
            if clicked {
                // Окно причины обязательно там, где домен его требует
                // (NA→источник, UserReview→InProgress, #2608).
                if Status::reason_required(from, to, prev) {
                    self.reason_modal = ReasonModal {
                        attach: Default::default(),
                        open: true,
                        action: format!("status:{name}"),
                        number: card.number,
                        reason: String::new(),
                        target: String::new(),
                    };
                } else {
                    self.params_patch(card, serde_json::json!({ "status": name }));
                }
            }
        }
        // Done: возврат в работу — обычная кнопка, не залитая (#2608).
        if from == Status::Done && crate::widgets::ghost_button(ui, "▷  Вернуть в работу")
        {
            self.reopen_modal(card);
        }
    }

    /// Статус в «Параметрах» — только показ пилюлей (#2373): переходы
    /// живут кнопками в шапке карточки, комбо удалено по слову владельца.
    fn params_status(
        &self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        label_id: egui::Id,
    ) -> egui::Rect {
        // Needs attention — красный тег в рамке эталона (bg-error/10,
        // border-error/40, #2531 S4); прочие статусы — plain-текст.
        let accent = theme::status_accent(&card.status);
        if card.status == "Needs attention" {
            return egui::Frame::new()
                .fill(theme::alpha(theme::ERROR, 64))
                .stroke(egui::Stroke::new(1.0, theme::alpha(theme::ERROR, 190)))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
                .inner_margin(egui::Margin::symmetric(8, 2))
                .show(ui, |ui| {
                    ui.label(RichText::new(status_label(&card.status)).color(accent))
                })
                .response
                .labelled_by(label_id)
                .rect;
        }
        ui.label(RichText::new(status_label(&card.status)).color(accent))
            .labelled_by(label_id)
            .rect
    }

    fn params_patch(&self, card: &crate::api::TaskCard, mut body: serde_json::Value) {
        // Выход из Analys (#2412, скрин владельца): гейт сервера требует
        // явные Priority/Automerge, а UI пустой приоритет показывает как
        // «Средний» — добиваем отображаемые значения в тот же PATCH
        // (гейт «заполни и перейди» одним вызовом разрешает), иначе клик
        // по статус-кнопке упирался в отказ при выбранном «Среднем».
        if card.status == "Analys"
            && body.get("status").and_then(|s| s.as_str()) != Some("Deleted")
            && body.get("status").is_some()
        {
            if let Some(obj) = body.as_object_mut() {
                obj.entry("priority").or_insert_with(|| {
                    serde_json::json!(if card.priority.is_empty() {
                        "medium"
                    } else {
                        card.priority.as_str()
                    })
                });
                obj.entry("automerge")
                    .or_insert_with(|| serde_json::json!(card.automerge));
            }
        }
        self.api.spawn_send(
            self.tx(),
            "PATCH".into(),
            format!("/api/tasks/{}", card.number),
            body,
        );
    }

    /// Enum-значение «Параметров»: комбо + PATCH при смене (#2372);
    /// подпись строки рисует param_row вызывающего.
    fn params_enum(
        &self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        cfg: EnumParamCfg,
        current: String,
    ) -> egui::Rect {
        let mut v = current.clone();
        // Компактное цветное комбо в духе пилюли макета: текст значения
        // тонирован цветом поля (тип/приоритет), ширина — пилюльная.
        let selected = cfg
            .opts
            .iter()
            .find(|(val, _)| *val == v.as_str())
            .map(|(_, l)| *l)
            .unwrap_or(&v)
            .to_string();
        // Все четыре селекта — строго нейтральные тёмные эталона
        // (#2531 S4): рамка #262b30, белый текст, радиус поля 3px.
        // Акцентная тонировка цветом поля (D1) эталоном не принята.
        let color = theme::TEXT;
        let resp = ui
            .scope(|ui| {
                let st = ui.style_mut();
                st.spacing.interact_size.y = 20.0;
                st.spacing.button_padding = egui::vec2(10.0, 2.0);
                st.visuals.override_text_color = Some(color);
                for w in [
                    &mut st.visuals.widgets.inactive,
                    &mut st.visuals.widgets.hovered,
                    &mut st.visuals.widgets.open,
                ] {
                    w.bg_fill = theme::FIELD_BG;
                    w.weak_bg_fill = theme::FIELD_BG;
                    w.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
                    w.corner_radius = egui::CornerRadius::same(theme::RADIUS_TAG);
                }
                let resp = egui::ComboBox::from_id_salt(cfg.id)
                    .selected_text(RichText::new(selected).color(color))
                    .width(132.0)
                    .show_ui(ui, |ui| {
                        for (val, label) in cfg.opts {
                            ui.selectable_value(&mut v, (*val).to_string(), *label);
                        }
                    })
                    .response;
                // Тонкий шеврон пейтером (общий хелпер комбобоксов).
                crate::widgets::combo_chevron(ui, resp.rect);
                resp
            })
            .inner;
        let rect = resp.labelled_by(cfg.label_id).rect;
        if v != current {
            self.params_patch(card, serde_json::json!({ (cfg.field): v }));
        }
        rect
    }

    /// Строка панели параметров: подпись слева (её id — доступное имя
    /// значения, #2371), значение справа; замыкание возвращает
    /// прямоугольник значения — от его высоты считается шаг строк.
    fn param_row(
        ui: &mut egui::Ui,
        label: &str,
        value: impl FnOnce(&mut egui::Ui, egui::Id) -> egui::Rect,
    ) {
        let top = ui.cursor().min.y;
        let mut content_h = 0.0f32;
        ui.horizontal(|ui| {
            let lab = ui.label(RichText::new(label).color(theme::TEXT_DIM));
            let lab_id = lab.id;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                content_h = value(ui, lab_id).height();
            });
        });
        // Шаг строк (D1 #2425): стек egui отдаёт строке 34px (interact),
        // цель макета — шаг ~26px, но не уже фактического контента:
        // многострочная Ветка/PR обязаны раздвигать строки, иначе
        // налезают друг на друга (пины card_params_geometry, #2425).
        let used = ui.cursor().min.y - top;
        let step = (content_h + 6.0).max(26.0);
        ui.add_space(step - used);
    }

    /// Шапка панели параметров: только «ПАРАМЕТРЫ» — тега
    /// «ЗАДАЧА-N» справа эталон не имеет (#2531 S4).
    fn params_header(ui: &mut egui::Ui, _number: i64) {
        ui.label(
            RichText::new("ПАРАМЕТРЫ")
                .monospace()
                .size(12.0)
                .color(theme::TEXT_DIM),
        );
    }

    /// Строка параметров «Да/Нет» plain-текстом эталона (#2531 S4):
    /// «Да» — mint, «Нет» — приглушённо, с заглавной буквы.
    fn param_yes_no(ui: &mut egui::Ui, label: &str, yes: bool) {
        Self::param_row(ui, label, |ui, lab| {
            let (text, color) = if yes {
                ("Да", theme::MINT)
            } else {
                ("Нет", theme::TEXT_DIM)
            };
            ui.label(RichText::new(text).color(color))
                .labelled_by(lab)
                .rect
        });
    }

    /// Автомерж: обычный текст «Да»/«Нет» эталона (#2531 S4),
    /// клик переключает значение тем же PATCH (плашка-пилюля
    /// прежней формы эталоном не принята).
    fn params_automerge(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        lab: egui::Id,
    ) -> egui::Rect {
        let (text, color) = if card.automerge {
            ("Да", theme::MINT)
        } else {
            ("Нет", theme::TEXT_DIM)
        };
        // Высота слота строки Параметров (~26px): глобальная высота
        // контролов 34pt сужается локально, как у комбо-пилюль.
        let resp = ui
            .scope(|ui| {
                let st = ui.style_mut();
                st.spacing.interact_size.y = 20.0;
                st.spacing.button_padding = egui::vec2(10.0, 2.0);
                ui.add(
                    egui::Button::new(RichText::new(text).color(color))
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(egui::Stroke::NONE),
                )
            })
            .inner
            .labelled_by(lab);
        let rect = resp.rect;
        if resp.clicked() {
            self.params_patch(card, serde_json::json!({ "automerge": !card.automerge }));
        }
        rect
    }

    /// Строка «Ветка»: моноширинное имя, пустое — прочерк.
    fn params_branch(ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        Self::param_row(ui, "Ветка", |ui, _lab| {
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                crate::widgets::wrap_label(
                    ui,
                    RichText::new(crate::widgets::soft_breaks(
                        &card.branch.clone().unwrap_or_else(|| "—".into()),
                    ))
                    .monospace()
                    .color(theme::TEXT_DIM),
                )
                .rect
            })
            .inner
        });
    }

    /// Строка «PR»: ссылка в ячейке или прочерк.
    fn params_pr(ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        Self::param_row(ui, "PR", |ui, _lab| match &card.pr {
            Some(pr) => {
                // Человекочитаемая подпись (#2443): полный URL с
                // percent-encoded кириллицей занимал 5-6 строк;
                // показываем «PR #N · owner/repo», ссылка ведёт на URL.
                // Прочий длинный URL рвётся по мягким точкам внутри
                // ячейки (#2397-overflow-3): set_max_width заставляет
                // Label враппиться в ячейке.
                ui.scope(|ui| {
                    ui.set_max_width(320.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    ui.hyperlink_to(
                        egui::RichText::new(crate::widgets::soft_breaks(&pr_link_label(pr)))
                            .color(theme::MINT),
                        pr.clone(),
                    )
                    .rect
                })
                .inner
            }
            None => ui.label(RichText::new("—").color(theme::TEXT_DIM)).rect,
        });
    }

    /// Панель «Параметры» макета (#2370): статус и enum-поля редактируемы
    /// (#2372), пустое показывает дефолт создания; ветка/PR/direct — показ.
    fn card_params(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        stretch_h: f32,
    ) -> egui::Rect {
        let resp = egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                // Правая панель тянется по высоте левой колонки
                // (items-stretch эталона, #2531 S4): min_height минус
                // поля фрейма (16×2).
                ui.set_min_height((stretch_h - 32.0).max(0.0));
                // Шаг строк макета ~26px (D1 #2425): вертикальный
                // интервал дефолтного стека egui съедал ~17px на строку.
                ui.spacing_mut().item_spacing.y = 1.0;
                Self::params_header(ui, card.number);
                ui.separator();
                ui.add_space(6.0);
                Self::param_row(ui, "Статус", |ui, lab| {
                    self.params_status(ui, card, lab)
                });
                Self::param_row(ui, "Тип", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        EnumParamCfg {
                            label_id: lab,
                            id: "param_kind",
                            field: "kind",
                            opts: &KIND_OPTIONS,
                        },
                        card.kind.clone().unwrap_or_else(|| "feature".into()),
                    )
                });
                let depth = param_or(&card.depth, "full");
                // Порядок строк — эталон task_status_* (#2425, S7 #2508):
                // Статус, Тип, Глубина, Приоритет, Сложность, Прямая,
                // Автомерж, Ветка, PR. Строки «Факт-трек» в эталоне нет.
                Self::param_row(ui, "Глубина", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        EnumParamCfg {
                            label_id: lab,
                            id: "param_depth",
                            field: "depth",
                            opts: &DEPTH_OPTIONS,
                        },
                        depth.clone(),
                    )
                });
                let prio = param_or(&card.priority, "medium");
                Self::param_row(ui, "Приоритет", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        EnumParamCfg {
                            label_id: lab,
                            id: "param_priority",
                            field: "priority",
                            opts: &PRIORITY_OPTIONS,
                        },
                        prio,
                    )
                });
                let cx = param_or(&card.complexity, "regular");
                Self::param_row(ui, "Сложность", |ui, lab| {
                    self.params_enum(
                        ui,
                        card,
                        EnumParamCfg {
                            label_id: lab,
                            id: "param_complexity",
                            field: "complexity",
                            opts: &COMPLEXITY_OPTIONS,
                        },
                        cx,
                    )
                });
                Self::param_yes_no(ui, "Прямая", card.direct);
                Self::param_row(ui, "Автомерж", |ui, lab| {
                    self.params_automerge(ui, card, lab)
                });
                Self::params_branch(ui, card);
                Self::params_pr(ui, card);
            });
        resp.response.rect
    }

    /// Панель секции тела (#2370): моноширинный заголовок в цвете
    /// секции (Итог — mint, Постановка — sky) + hairline + markdown.
    /// Вложения, привязанные к тексту секции ссылкой на файл,
    /// рендерятся карточками в самом блоке (C4 #2508).
    fn section_panel(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        title: &str,
        md: &str,
    ) -> egui::Rect {
        let resp = egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                if !title.is_empty() {
                    // Заголовок секции эталона (#2531 S4): капс без
                    // ромбиков, кнопка «Вложение» в шапке справа.
                    // Клик заявляет целью поле комментария: у живого
                    // контура нет поля-якоря секции, файл уходит в
                    // форму комментария и виден в её чипах.
                    let color = if title.eq_ignore_ascii_case("Итог") {
                        theme::MINT
                    } else if title.eq_ignore_ascii_case("Постановка") {
                        theme::SKY
                    } else {
                        theme::TEXT_DIM
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(title.to_uppercase())
                                .monospace()
                                .size(12.0)
                                .color(color),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Скрепка у «Вложение» эталона (#2551 S4):
                            // иконка рисуется поверх кнопки слева от текста.
                            let btn = egui::Button::new(
                                RichText::new("   Вложение")
                                    .size(12.0)
                                    .color(theme::TEXT_DIM),
                            )
                            .fill(egui::Color32::TRANSPARENT)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(egui::CornerRadius::same(3));
                            let btn_resp = ui.add(btn).accessible_name("Вложение");
                            crate::icons::clip_icon_at(
                                ui.painter(),
                                egui::Rect::from_min_size(
                                    btn_resp.rect.min,
                                    egui::vec2(14.0, 14.0),
                                )
                                .translate(egui::vec2(5.0, 5.0)),
                                14.0,
                                theme::TEXT_DIM,
                            );
                            if btn_resp.clicked() {
                                self.attach_focus = Some(crate::attach::AttachTarget::Comment);
                                #[cfg(target_arch = "wasm32")]
                                crate::web_transport::open_file_picker(self.tx());
                            }
                        });
                    });
                    ui.separator();
                }
                crate::widgets::markdown(ui, &mut self.commonmark, md);
                // Дубли между блоками исключены: вложение, уже
                // показанное в «Итоге», в «Постановке» не повторяется.
                let other_md: &str = if title.eq_ignore_ascii_case("Постановка") {
                    &card.result
                } else {
                    ""
                };
                let linked: Vec<&crate::api::AttachmentRow> =
                    crate::attach::attachments_linked_to(&card.attachments, md)
                        .into_iter()
                        .filter(|a| !other_md.contains(&format!("/attachments/{}", a.id)))
                        .collect();
                if !linked.is_empty() {
                    ui.add_space(10.0);
                    ui.separator();
                    for att in linked {
                        crate::attach::attachment_card(ui, att);
                    }
                }
            });
        let rect = resp.response.rect;
        ui.add_space(12.0);
        rect
    }

    /// Контекстный топбар карточки (S7 #2508): общий каркас шапки
    /// приложения ([`crate::page::top_bar`] — та же высота, поле и линия
    /// низа, что у проектной и глобальной шапок). «← Доска» | `#N`;
    /// действия по статусу справа. Возврат на доску закрывает карточку.
    /// Табы каналов здесь НЕ рисуем (#2528): фильтр комментариев живёт
    /// только в секции комментариев (comments_tabs) — дубль из топбара
    /// удалён по слову владельца.
    pub(crate) fn card_top_bar(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        // Поле шапки — окно минус общие поля; раскладка в две строки
        // выбирается по нему же (см. card_top_controls).
        let inner = ui.available_width() - 2.0 * crate::page::gutter(ui.available_width());
        let back = crate::page::top_bar(ui, "card_top", inner < 700.0, |ui| {
            self.card_top_controls(ui, card)
        });
        if back {
            self.card = None;
        }
    }

    /// Ряды контролов шапки карточки.
    fn card_top_controls(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) -> bool {
        let mut back = false;
        let mut back_btn = |ui: &mut egui::Ui, this: &mut Self| {
            if crate::widgets::text_button_named(
                ui,
                RichText::new("← Доска").color(theme::TEXT),
                "К доске",
            ) {
                back = true;
                let _ = this;
            }
            ui.separator();
            ui.label(
                RichText::new(format!("#{}", card.number))
                    .strong()
                    .color(theme::MINT),
            );
        };
        let avail = ui.available_width();
        // Однорядная раскладка — только где ряд действий влезает
        // (поле шапки ≥ 700): на 461 прежний порог распирал страницу за
        // вьюпорт (S4).
        if avail >= 700.0 {
            ui.horizontal(|ui| {
                back_btn(ui, self);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.header_delete(ui, card);
                    if Self::show_close(card) {
                        ui.add_space(6.0);
                        self.close_button(ui, card, Self::close_filled(card));
                    }
                    ui.add_space(6.0);
                    // Переходы — LTR-группой: первичная первой слева
                    // (в чистом RTL ряд переходов шёл наоборот, S4).
                    ui.horizontal(|ui| {
                        self.status_primary(ui, card);
                    });
                });
            });
        } else {
            // Мобильная (#2531 S4, эталон task_mobile_actions_wrap):
            // Закрыть/Удалить справа в первой строке, primary — второй;
            // ряды общей шапки (h-12 + 40).
            crate::page::top_bar_row(ui, crate::page::TOP_BAR_ROW_PAD, |ui| {
                ui.horizontal(|ui| {
                    back_btn(ui, self);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.header_delete(ui, card);
                        if Self::show_close(card) {
                            ui.add_space(6.0);
                            self.close_button(ui, card, Self::close_filled(card));
                        }
                    });
                });
            });
            crate::page::top_bar_row(ui, crate::page::TOP_BAR_NAV_PAD, |ui| {
                ui.horizontal_wrapped(|ui| {
                    self.status_primary(ui, card);
                });
            });
        }
        back
    }
    pub(crate) fn card_view(&mut self, ui: &mut egui::Ui) {
        let Some(card) = self.card.clone() else {
            return;
        };
        // Центрированная колонка и страничный скролл у края окна —
        // общий каркас страницы (#2397-3: локального скролла у колонки
        // макета нет).
        crate::page::page_scroll(ui, "card-page-scroll", |ui| {
            // Заголовок задачи — шапка страницы (headline-lg эталона
            // task_*, без глитча): тот же кегль и направляющие, что у
            // остальных экранов; мягкие разрывы — длинным токенам имени.
            crate::page::page_header(
                ui,
                crate::page::PageHead {
                    title: &crate::widgets::soft_breaks(&card.title),
                    glitch: false,
                    count_text: None,
                    action: None,
                    eyebrow: None,
                },
            );
            let result_md = if card.result.trim().is_empty() {
                "Итога ещё нет.".to_string()
            } else {
                card.result.clone()
            };
            // Раскладка эталона (S7 #2508): слева «Ответы владельцу»,
            // справа «Параметры» (65/35 на широкой ширине); ниже на всю
            // ширину «Итог», затем «Постановка». Узкая ширина — тот же
            // порядок одним стеком.
            if ui.available_width() >= 1000.0 {
                let total = ui.available_width();
                // allocate_ui_with_layout с точной шириной: scope в
                // horizontal_top ширину не держит (textarea формы
                // с desired_width INF распирает колонку за страницу).
                ui.horizontal_top(|ui| {
                    let left_resp = ui.allocate_ui_with_layout(
                        egui::vec2(total * 0.65 - 8.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            self.card_comments(ui, &card);
                        },
                    );
                    let left_h = left_resp.response.rect.height();
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(total * 0.35 - 8.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            self.card_params(ui, &card, left_h);
                        },
                    );
                });
            } else {
                self.card_comments(ui, &card);
                ui.add_space(12.0);
                self.card_params(ui, &card, 0.0);
            }
            ui.add_space(12.0);
            self.section_panel(ui, &card, "Итог", &result_md);
            ui.add_space(4.0);
            self.section_panel(ui, &card, "Постановка", &card.statement.clone());
            self.attachments_strip(ui, &card);
        });
    }
}

/// Подпись ссылки PR эталона (#2531 S4): «uwuwu-agent#567» из URL
/// вида host/owner/repo/pull(s)/N; что не разобралось — URL
/// целиком (разрыв по мягким точкам — у вызывающего). Прежний
/// формат #2443 «PR #N · owner/repo» эталоном не принят.
pub(crate) fn pr_link_label(url: &str) -> String {
    let path = url
        .split_once("://")
        .map(|(_, rest)| rest.split_once('/').map(|(_, p)| p).unwrap_or(rest))
        .unwrap_or(url)
        .trim_matches('/');
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for (i, seg) in segs.iter().enumerate() {
        if (*seg == "pull" || *seg == "pulls") && i >= 2 {
            if let Some(num) = segs.get(i + 1) {
                if num.chars().all(|c| c.is_ascii_digit()) && !num.is_empty() {
                    return format!("{}#{num}", segs[i - 1]);
                }
            }
        }
    }
    // Прочий URL: декодированный (кириллица вместо %D0…) и обрезанный
    // с многоточием в середине — полный текст остался в href (#2443).
    let decoded = crate::widgets::percent_decode_display(url);
    let chars: Vec<char> = decoded.chars().collect();
    if chars.len() > 56 {
        let head: String = chars[..38].iter().collect();
        let tail: String = chars[chars.len() - 14..].iter().collect();
        format!("{head}…{tail}")
    } else {
        decoded
    }
}

/// Значение поля параметров или дефолт создания, когда поле пусто.
fn param_or(value: &str, default: &str) -> String {
    if value.is_empty() {
        default.to_string()
    } else {
        value.to_string()
    }
}

fn status_of(raw: &str) -> Option<uwuwu_domain::Status> {
    uwuwu_domain::Status::parse_strict(raw)
}

pub(crate) fn status_name(s: uwuwu_domain::Status) -> &'static str {
    match s {
        uwuwu_domain::Status::Empty => "—",
        other => other.name(),
    }
}

/// Все resume-стадии из Needs attention (#2409): список выбора в
/// модалке причины для легаси-строк без prev_status. Фильтр —
/// доменный судья перехода с ответом по классам карточки (#2608):
/// Design/ReviewPlan прямой/быстрой строке пикер не предлагает.
/// Варианты пикера по классам строки (direct, глубина строкой) —
/// точка входа модалки, где полной карточки под рукой нет.
pub(crate) fn resume_targets_for(direct: bool, depth_name: &str) -> Vec<uwuwu_domain::Status> {
    use uwuwu_domain::Status as S;
    let depth = uwuwu_domain::Depth::from_name(depth_name).unwrap_or(uwuwu_domain::Depth::Full);
    S::ALL
        .into_iter()
        .filter(|s| {
            S::can_resume_after_answer(*s)
                && S::can_transition_with_answer(
                    S::NeedsAttention,
                    *s,
                    direct,
                    depth,
                    Some("ответ"),
                    None,
                )
        })
        .collect()
}

/// Стадия-источник из prev_status карточки, если записана и валидна
/// как цель возврата (#2409/#2410): prev вне resume-множества
/// (Done/Deleted) читается как отсутствие источника — пикер
/// в модалке, зеркаля серверный гард.
pub(crate) fn prev_of(card: &crate::api::TaskCard) -> Option<uwuwu_domain::Status> {
    card.prev_status
        .as_deref()
        .and_then(status_of)
        .filter(|p| uwuwu_domain::Status::can_resume_after_answer(*p))
}

/// Легальные цели перехода из текущего статуса (#2608): доменный
/// вердикт `can_transition_with` (direct/глубина/prev — параметры
/// строки), минус рендерные исключения UI-контракта: цель Needs
/// attention ставит агент вопросом, цель Deleted ведёт «Удалить».
/// Из NA — стадия-источник и всегда «Проверка владельцем» (дверь
/// без окна); без prev кнопок в шапке нет — пикер в модалке (#2409).
fn transition_targets(card: &crate::api::TaskCard) -> Vec<uwuwu_domain::Status> {
    use uwuwu_domain::Status as S;
    let Some(current) = status_of(&card.status) else {
        return Vec::new();
    };
    if current == S::NeedsAttention {
        // Дверь в UserReview всегда есть, но не дублем источника
        // (prev = Review — та же кнопка, #2608 ревью). Источник в
        // дизайн-стадии при Direct/Fast сервер отклоняет — кнопка
        // не предлагается и не заливается (акцент — дверь UserReview).
        let depth = App::depth_of(card);
        let banned_source = prev_of(card).is_some_and(|p| {
            matches!(p, S::Design | S::ReviewPlan)
                && (card.direct || depth == uwuwu_domain::Depth::Fast)
        });
        let mut targets = if banned_source {
            Vec::new()
        } else {
            prev_of(card).into_iter().collect::<Vec<_>>()
        };
        if !targets.contains(&S::UserReview) {
            targets.push(S::UserReview);
        }
        return targets;
    }
    let depth = App::depth_of(card);
    S::ALL
        .into_iter()
        .filter(|to| {
            *to != current
                && *to != S::NeedsAttention
                && *to != S::Deleted
                && S::can_transition_with(current, *to, card.direct, depth)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{pr_link_label, prev_of, resume_targets_for, transition_targets};
    use uwuwu_domain::{Depth, PrimaryAction, Status};

    fn card(
        status: Status,
        direct: bool,
        depth: &str,
        prev_status: Option<&str>,
    ) -> crate::api::TaskCard {
        crate::api::TaskCard {
            number: 1,
            project: "uwuwu".into(),
            title: "t".into(),
            status: status.name().to_string(),
            kind: None,
            priority: "medium".into(),
            complexity: "regular".into(),
            depth: depth.into(),
            automerge: false,
            direct,
            branch: None,
            pr: None,
            prev_status: prev_status.map(str::to_string),
            statement: String::new(),
            result: String::new(),
            comments: Vec::new(),
            sessions: Vec::new(),
            attachments: Vec::new(),
        }
    }

    /// Полнота кнопок (#2608, tester): каждая доменно-разрешённая
    /// цель — кнопка (пропавшая кнопка Draft→Analys прежним пином не
    /// ловилась: проверялось только «нет лишних»). Залитое действие
    /// обязано существовать как кнопка: GoTo-цель в списке целей,
    /// Close — только при доменном can_close.
    fn assert_buttons_match_domain(
        card: &crate::api::TaskCard,
        from: Status,
        targets: &[Status],
        primary: Option<PrimaryAction>,
    ) {
        let direct = card.direct;
        let depth = Depth::from_name(&card.depth).unwrap_or(Depth::Full);
        let depth_name = card.depth.as_str();
        let prev = card.prev_status.as_deref();
        let prev_status = prev_of(card);
        if from == Status::NeedsAttention && prev_status.is_none() {
            // Полнота пикера (#2608, тест-ревью): точное множество
            // вариантов выводится доменным судьёй по resume-набору —
            // пропавший вариант пикера непустотой не ловится.
            let expected: Vec<Status> = Status::ALL
                .into_iter()
                .filter(|to| {
                    Status::can_resume_after_answer(*to)
                        && Status::can_transition_with_answer(
                            from,
                            *to,
                            direct,
                            depth,
                            Some("ответ"),
                            None,
                        )
                })
                .collect();
            assert_eq!(
                resume_targets_for(card.direct, &card.depth),
                expected,
                "пикер неполон: direct={direct} depth={depth_name}"
            );
        } else if from == Status::NeedsAttention {
            // NA с источником: кандидаты — источник и дверь
            // UserReview; оставляет их тот же доменный судья
            // (запрещённый источник Design/ReviewPlan отсекается).
            let mut expected: Vec<Status> = Vec::new();
            for to in [prev_status, Some(Status::UserReview)]
                .into_iter()
                .flatten()
            {
                let allowed = !expected.contains(&to)
                    && Status::can_transition_with_answer(
                        from,
                        to,
                        direct,
                        depth,
                        Some("ответ"),
                        prev_status,
                    );
                if allowed {
                    expected.push(to);
                }
            }
            assert_eq!(
                targets,
                expected.as_slice(),
                "NA-кнопки неполны: direct={direct} depth={depth_name} prev={prev:?}"
            );
        } else {
            let expected: Vec<Status> = Status::ALL
                .into_iter()
                .filter(|to| {
                    *to != from
                        && *to != Status::NeedsAttention
                        && *to != Status::Deleted
                        && Status::can_transition_with(from, *to, direct, depth)
                })
                .collect();
            assert_eq!(
                targets,
                expected.as_slice(),
                "кнопок меньше доменного вердикта: from={from:?} direct={direct} depth={depth_name}"
            );
        }
        if let Some(PrimaryAction::GoTo(to)) = primary {
            assert!(
                targets.contains(&to),
                "залитая цель без кнопки: from={from:?} to={to:?} direct={direct} depth={depth_name} prev={prev:?}"
            );
        }
        if primary == Some(PrimaryAction::Close) {
            assert!(
                Status::can_close(from),
                "залитое «Закрыть» вне can_close: from={from:?}"
            );
        }
    }

    /// Пин перебором (#2608, срез 6): для каждого статуса × direct ×
    /// глубины × prev цели кнопки уникальны, залитых действий не
    /// больше одного (GoTo по целям + Close), в ReviewResult — ни
    /// одного. NA-ветка без prev рендерит только пикер (как
    /// status_primary), поэтому перебору целей не подлежит.
    /// Одна комбинация перебора пина нише: карточка строится
    /// вызывающим тестом, здесь — только вердикты и счётчики.
    fn assert_combo(
        card: &crate::api::TaskCard,
        from: Status,
        direct: bool,
        depth_name: &str,
        prev: Option<&str>,
    ) {
        let depth = Depth::from_name(depth_name).unwrap_or(Depth::Full);
        let prev_status = prev_of(card);
        let primary = Status::primary_action(from, direct, depth, prev_status);
        let targets: Vec<Status> = if from == Status::NeedsAttention && prev_status.is_none() {
            // Пикер модалки: каждый вариант обязан пропускаться
            // доменным судьёй с ответом (#2608 ревью, четвёртый путь).
            for to in resume_targets_for(card.direct, &card.depth) {
                assert!(
                    Status::can_transition_with_answer(
                        from,
                        to,
                        direct,
                        depth,
                        Some("ответ"),
                        prev_status
                    ),
                    "пикер предлагает запрещённую стадию: to={to:?} direct={direct} depth={depth_name}"
                );
            }
            Vec::new()
        } else {
            transition_targets(card)
        };
        for (i, to) in targets.iter().enumerate() {
            assert!(
                !targets[..i].contains(to),
                "дубль целей: from={from:?} direct={direct} depth={depth_name} prev={prev:?} targets={targets:?}"
            );
            // Каждая предложенная кнопка обязана пропускаться доменным
            // судьёй с ответом (NA-источник — с причиной) — кнопки в
            // запрещённую сервером стадию не существует.
            assert!(
                Status::can_transition_with_answer(from, *to, direct, depth, Some("ответ"), prev_status),
                "кнопка в запрещённую стадию: from={from:?} to={to:?} direct={direct} depth={depth_name} prev={prev:?}"
            );
        }
        assert_buttons_match_domain(card, from, &targets, primary);
        let filled_go = targets
            .iter()
            .filter(|to| primary == Some(PrimaryAction::GoTo(**to)))
            .count();
        let filled_close = usize::from(primary == Some(PrimaryAction::Close));
        assert!(
            filled_go + filled_close <= 1,
            "больше одной залитой: from={from:?} direct={direct} depth={depth_name} prev={prev:?}"
        );
        if from == Status::ReviewResult {
            assert_eq!(
                filled_go + filled_close,
                0,
                "ReviewResult без залитых: direct={direct} depth={depth_name}"
            );
        }
    }

    #[test]
    fn transition_targets_unique_and_at_most_one_filled() {
        let prevs = [
            None,
            Some("Review"),
            Some("In Progress"),
            Some("Done"),
            Some("Design"),
            Some("Plan review"),
            // prev вне resume-множества: пикер, а не кнопка источника.
            Some("Todo"),
        ];
        for from in Status::ALL {
            for direct in [false, true] {
                for depth_name in ["full", "lite", "fast"] {
                    for prev in prevs {
                        assert_combo(
                            &card(from, direct, depth_name, prev),
                            from,
                            direct,
                            depth_name,
                            prev,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pr_link_label_shortens_pull_url() {
        assert_eq!(
            pr_link_label("https://github.com/yurvon-screamo/uwuwu-agent/pull/2371"),
            "uwuwu-agent#2371"
        );
        assert_eq!(
            pr_link_label("https://git.example.com/owner/repo/pulls/42"),
            "repo#42"
        );
        // Не PR-URL — без изменений; относительный путь тоже разбирается.
        assert_eq!(
            pr_link_label("https://example.com/some/page"),
            "https://example.com/some/page"
        );
        assert_eq!(pr_link_label("owner/repo/pull/7"), "repo#7");
    }
}

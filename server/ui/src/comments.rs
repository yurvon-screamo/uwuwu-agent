//! Комментарии карточки задачи (#2370): вкладки по ролям, лента, форма.

use super::app::{actor_label, App};
use crate::theme;
use egui::RichText;

impl App {
    /// Комментарии макета: единый контейнер с рамкой (#2531 S4,
    /// эталон task_wide) — шапка, вкладки каналов, лента и форма
    /// комментария ВНИЗУ контейнера (прежняя форма над лентой и
    /// без контейнера — расхождение аудита).
    pub(crate) fn card_comments(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(theme::heading("Ответы владельцу", 18.0, theme::TEXT));
                    crate::widgets::count_chip(ui, &card.comments.len().to_string(), theme::TEXT);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("по времени")
                                .monospace()
                                .size(12.0)
                                .color(theme::TEXT_DIM),
                        );
                    });
                });
                ui.add_space(6.0);
                self.comments_tabs(ui, card);
                ui.separator();
                self.comments_list(ui, card);
                ui.separator();
                self.comment_form(ui, card);
            });
    }

    /// Вкладки ленты по каналам (#2399; режима «все» нет с #2530):
    /// фильтр — всегда ровно один присутствующий канал; открытие
    /// карточки (или пустой/протухший фильтр) = первый таб.
    fn comments_tabs(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let tabs = comment_tab_kinds(&card.comments);
        if !tabs.contains(&self.comment_filter) {
            self.comment_filter = tabs.first().cloned().unwrap_or_default();
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for f in tabs {
                let n = card
                    .comments
                    .iter()
                    .filter(|c| c.channel_name() == f)
                    .count();
                let active = self.comment_filter == f;
                // Вкладка макета: подпись и счётчик отдельным чипом;
                // активная — залитый блок, неактивная — прозрачная.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let text = RichText::new(tab_label(&f)).color(if active {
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
                        .corner_radius(egui::CornerRadius::same(4));
                    if ui.add(btn).clicked() {
                        self.comment_filter = f.clone();
                    }
                    crate::widgets::count_chip(ui, &n.to_string(), theme::TEXT_DIM);
                });
            }
        });
    }

    /// Лента отфильтрованных комментариев; пустой фильтр — пояснение.
    fn comments_list(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let mut shown = 0usize;
        for c in &card.comments {
            if !self.comment_filter.is_empty() && c.channel_name() != self.comment_filter {
                continue;
            }
            shown += 1;
            self.comment_item(ui, card, c);
        }
        if shown == 0 {
            ui.label(RichText::new("Комментариев пока нет").color(theme::TEXT_DIM));
            ui.add_space(12.0);
        }
    }

    /// Форма нового комментария: поле, подсказка, «Отправить».
    /// Без собственной рамки (#2531 S4): живёт внутри единого
    /// контейнера секции; скрепка и Отправить — одной строкой.
    fn comment_form(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::Comment);
        ui.vertical(|ui| {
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
            crate::attach::attach_field_widget(
                ui,
                &mut self.comment_text,
                &mut self.comment_attach,
                &mut self.attach_focus,
                crate::attach::AttachTarget::Comment,
                &attach_ctx,
                crate::attach::AttachFieldCfg {
                    hint: "Написать комментарий...",
                    rows: 5,
                    height: None,
                    mono: false,
                    // Кнопку прикрепления рисует ряд отправки ниже
                    // (S4: одна строка со скрепкой и Отправить).
                    attach_button: false,
                    header: None,
                },
            );
            ui.add_space(8.0);
            // Ряд отправки эталона: скрепка+«Прикрепить файл или
            // картинку» слева, «Отправить» с самолётиком справа
            // mint. Узкая форма (#2551 S4): две строки вместо
            // слипшегося ряда на 380px.
            let can_send = !self.comment_text.trim().is_empty() && !self.comment_attach.is_busy();
            let mut clip_clicked = false;
            let mut send_clicked = false;
            if ui.available_width() < 460.0 {
                ui.vertical(|ui| {
                    clip_clicked = Self::attach_clip_button(ui);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            send_clicked = crate::icons::send_primary_button(
                                ui,
                                "Отправить",
                                "Отправить",
                                can_send,
                            );
                        });
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    clip_clicked = Self::attach_clip_button(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        send_clicked = crate::icons::send_primary_button(
                            ui,
                            "Отправить",
                            "Отправить",
                            can_send,
                        );
                    });
                });
            }
            if clip_clicked {
                self.attach_focus = Some(crate::attach::AttachTarget::Comment);
                #[cfg(target_arch = "wasm32")]
                crate::web_transport::open_file_picker(attach_ctx.tx.clone());
            }
            if send_clicked {
                let text = self.comment_text.clone();
                let mut payload = serde_json::json!({ "text": text });
                // Канал формы (#2399 UC-3): канал цели ответа,
                // иначе выбранная вкладка, иначе — пользовательский.
                let form_channel = match self.reply_to {
                    // Ответ на системный комментарий тоже не может
                    // уйти в system (зарезервирован): пользователь
                    // пишет в user с цитатой, а не получает 400.
                    Some(rid) => card
                        .comments
                        .iter()
                        .find(|c| c.id == rid)
                        .map(|c| c.channel_name())
                        .filter(|ch| ch != "system")
                        .unwrap_or_else(|| "user".to_string()),
                    // Системный канал владельцу запрещён сервером:
                    // с вкладки «Система» без цели ответа форма
                    // пишет в пользовательский канал, а не падает.
                    // Быстрая форма «Ответы владельцу» пишет
                    // в user независимо от выбранной вкладки (S7).
                    None => "user".to_string(),
                };
                payload["channel"] = serde_json::json!(form_channel);
                let ids = self.comment_attach.ids();
                if !ids.is_empty() {
                    payload["attachment_ids"] = serde_json::json!(ids);
                }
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
    }

    /// Кнопка прикрепления формы комментария (#2551 S4): скрепка
    /// пейтером слева от текста; возвращает клик, фокус и пикер
    /// ставит вызывающий (общая точка широкой и узкой форм).
    fn attach_clip_button(ui: &mut egui::Ui) -> bool {
        let clip_btn = egui::Button::new(
            // Ведущие пробелы освобождают место скрепке слева от
            // текста (иконка рисуется пейтером поверх кнопки ниже).
            egui::RichText::new("    Прикрепить файл или картинку").color(theme::TEXT_DIM),
        )
        .fill(egui::Color32::TRANSPARENT)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(4))
        .min_size(egui::vec2(0.0, 34.0));
        let clip_resp = ui.add(clip_btn);
        crate::icons::clip_icon_at(
            ui.painter(),
            egui::Rect::from_min_size(clip_resp.rect.min, egui::vec2(18.0, 18.0))
                .translate(egui::vec2(6.0, 8.0)),
            18.0,
            theme::TEXT_DIM,
        );
        clip_resp.clicked()
    }

    /// Карточка одного комментария: иконка-глиф актора, автор, дата,
    /// тело и привязанные к комментарию вложения (C4 #2508).
    fn comment_item(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        c: &crate::api::CommentRow,
    ) {
        let tint = actor_tint(&c.actor_kind);
        let mut reply = false;
        egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                // Аватар слева, текст — колонкой у него (макет): тело
                // комментария выровнено по имени актора, не под аватар.
                ui.horizontal_top(|ui| {
                    // Квадратная аватарка 4px макета: линейная иконка
                    // актора по роли внутри бокса (#2531 S4 — вместо
                    // шрифтовых глифов и примитивов).
                    egui::Frame::new()
                        .fill(theme::alpha(tint, 24))
                        .stroke(egui::Stroke::new(1.0, theme::alpha(tint, 160)))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            crate::icons::actor_icon(ui, &c.actor_kind, 22.0, tint);
                        });
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(actor_caption(
                                    &c.actor_kind,
                                    c.actor_ref.as_deref(),
                                    &c.channel_name(),
                                ))
                                .monospace()
                                .size(13.0)
                                .color(theme::TEXT),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(crate::widgets::fmt_dt(c.created_ms))
                                            .monospace()
                                            .size(12.0)
                                            .color(theme::TEXT_DIM),
                                    );
                                },
                            );
                        });
                        crate::widgets::markdown(ui, &mut self.commonmark, &c.body);
                        for att in card
                            .attachments
                            .iter()
                            .filter(|a| a.comment_id == Some(c.id))
                        {
                            ui.add_space(6.0);
                            crate::attach::attachment_card(ui, att);
                        }
                        if crate::widgets::text_button(
                            ui,
                            RichText::new("Ответить").small().color(theme::TEXT_DIM),
                        ) {
                            reply = true;
                        }
                    });
                });
            });
        if reply {
            self.reply_to = Some(c.id);
        }
        ui.add_space(14.0);
    }
}

/// Список вкладок ленты по каналам (#2399): присутствующие каналы
/// в каноническом порядке; каналы вне списка — следом по алфавиту.
/// («Все» как вкладки нет с #2524: пустой фильтр = все каналы.)
fn comment_tab_kinds(comments: &[crate::api::CommentRow]) -> Vec<String> {
    // #2546: «Главная» (user) — всегда первая вкладка и дефолт,
    // даже если юзерских комментариев ещё нет (счётчик 0).
    // #2557: канонический цикл «user» пропускает — предустановлен выше,
    // иначе вкладка «Главная» рендерилась дважды.
    let mut tabs: Vec<String> = vec!["user".to_string()];
    for k in TAB_CHANNELS {
        if k != "user" && comments.iter().any(|c| c.channel_name() == *k) {
            tabs.push(k.to_string());
        }
    }
    let mut extra: Vec<String> = comments
        .iter()
        .map(|c| c.channel_name())
        .filter(|k| !tabs.contains(k))
        .collect();
    extra.sort();
    extra.dedup();
    tabs.extend(extra);
    tabs
}

/// Порядок вкладок комментариев по каналам (#2399): пользовательский
/// канал отдельно первым, дальше пары исполнитель+ревьювер по стадиям.
const TAB_CHANNELS: [&str; 6] = ["user", "analys", "design", "dev", "test", "system"];

/// Подпись автора комментария (#2605): роль — по kind; OAuth —
/// снимок имени клиента; неразрешённый автор (`agent`/`unknown`)
/// в парном канале несёт пояс стадии словами вкладок, роль внутри
/// пары не утверждается. Канал `user` пояса не получает.
pub(crate) fn actor_caption(kind: &str, actor_ref: Option<&str>, channel: &str) -> String {
    match kind {
        "oauth" => actor_ref
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "Агент".to_string()),
        "agent" | "unknown" | "" => match channel {
            "analys" | "design" | "dev" | "test" | "system" => {
                format!("Агент · {}", tab_label(channel))
            }
            _ => "Агент".to_string(),
        },
        other => actor_label(other).to_string(),
    }
}

/// Подписи вкладок каналов — формулировки макета Stitch.
pub(crate) fn tab_label(channel: &str) -> &'static str {
    match channel {
        "user" => "Главная",
        "analys" => "Аналитика",
        "design" => "Системный дизайн",
        "dev" => "Разработка",
        "test" => "Тестирование",
        "system" => "Система",
        _ => "Агент",
    }
}

/// Тинт актора для аватарки комментария (#2531 S4): глиф заменён
/// линейной иконкой `icons::actor_icon`, цвет роли сохранён.
fn actor_tint(kind: &str) -> egui::Color32 {
    match kind {
        // #2605: ревьюер аналитики — в семью аналитика.
        "owner" | "analyst" | "analyst-reviewer" => theme::SKY,
        "developer" | "tester" => theme::MINT,
        "design" | "plan-reviewer" | "code-quality-reviewer" | "test-reviewer" => theme::LAVENDER,
        "dreamer" => theme::AMBER,
        "system" | "tick" => theme::ERROR,
        _ => theme::TEXT_DIM,
    }
}

#[cfg(test)]
mod tests {
    use super::comment_tab_kinds;
    use crate::api::CommentRow;

    fn row(actor_kind: &str) -> CommentRow {
        CommentRow {
            id: 1,
            actor_kind: actor_kind.into(),
            actor_ref: None,
            channel: String::new(),
            body: String::new(),
            reply_to: None,
            created_ms: 0,
        }
    }

    /// #2605: подписи поименованных ролей не падают в родовое «Агент».
    #[test]
    fn actor_labels_name_every_pipeline_role() {
        use super::super::app::actor_label;
        assert_eq!(actor_label("analyst-reviewer"), "Ревью аналитики");
        assert_eq!(actor_label("dreamer"), "Дример");
        assert_eq!(actor_label("tick"), "Система");
    }

    /// #2605: OAuth-автор — снимок имени; исторический неразрешённый
    /// автор в парном канале несёт пояс стадии, в user — нет.
    #[test]
    fn actor_caption_oauth_snapshot_and_historical_belt() {
        use super::actor_caption;
        assert_eq!(actor_caption("oauth", Some("Grok"), "user"), "Grok");
        assert_eq!(actor_caption("oauth", None, "user"), "Агент");
        assert_eq!(actor_caption("agent", None, "analys"), "Агент · Аналитика");
        assert_eq!(actor_caption("agent", None, "user"), "Агент");
        assert_eq!(actor_caption("tick", None, "system"), "Система");
        assert_eq!(
            actor_caption("analyst-reviewer", None, "analys"),
            "Ревью аналитики"
        );
    }

    /// #2605 (пин тестера): пояс исторического автора — по всем
    /// парным каналам и всем неразрешённым kind; названный OAuth
    /// пояса не получает, пустой снимок честно деградирует в «Агент».
    #[test]
    fn actor_caption_belt_covers_every_pair_channel() {
        use super::actor_caption;
        for (channel, belt) in [
            ("analys", "Агент · Аналитика"),
            ("design", "Агент · Системный дизайн"),
            ("dev", "Агент · Разработка"),
            ("test", "Агент · Тестирование"),
            ("system", "Агент · Система"),
        ] {
            assert_eq!(actor_caption("agent", None, channel), belt, "{channel}");
            assert_eq!(actor_caption("unknown", None, channel), belt, "{channel}");
            assert_eq!(actor_caption("", None, channel), belt, "{channel}");
        }
        assert_eq!(actor_caption("oauth", Some("Grok"), "analys"), "Grok");
        assert_eq!(actor_caption("oauth", Some("  "), "dev"), "Агент");
        assert_eq!(actor_caption("oauth", Some(""), "user"), "Агент");
        assert_eq!(actor_caption("dreamer", None, "analys"), "Дример");
    }

    /// #2605 Low-2 ревью плана: полнота таблицы подписей пинится по
    /// канону domain — каждый агент и слот обязан иметь свою подпись,
    /// иначе новый kind молча станет «Агентом».
    #[test]
    fn every_canon_kind_has_own_label() {
        use super::super::app::actor_label;
        for a in uwuwu_domain::Agent::ALL {
            assert_ne!(
                actor_label(a.name()),
                "Агент",
                "kind {} без подписи в UI",
                a.name()
            );
        }
        for s in uwuwu_domain::Slot::ALL {
            assert_ne!(
                actor_label(s.actor_kind()),
                "Агент",
                "kind {} без подписи в UI",
                s.actor_kind()
            );
        }
    }

    /// #2557: «Главная» (user) — ровно одна и первая, есть юзерские
    /// комментарии или нет.
    #[test]
    fn tab_kinds_user_first_and_once() {
        let with_user = vec![row("owner"), row("developer")];
        assert_eq!(comment_tab_kinds(&with_user), vec!["user", "dev"]);
        let without_user = vec![row("developer")];
        assert_eq!(comment_tab_kinds(&without_user), vec!["user", "dev"]);
        assert!(comment_tab_kinds(&[]).iter().eq(["user"].iter()));
    }
}

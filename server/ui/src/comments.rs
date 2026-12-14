//! Комментарии карточки задачи (#2370): вкладки по ролям, лента, форма.

use super::app::{actor_label, App};
use crate::theme;
use egui::RichText;

impl App {
    /// Комментарии макета (#2370): вкладки по ролям со счётчиками,
    /// карточки с иконкой актора и датой, форма ответа внизу.
    pub(crate) fn card_comments(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        ui.add_space(8.0);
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
        // Быстрая форма — вверху секции (S7 #2508), лента ниже.
        self.comment_form(ui, card);
        ui.add_space(10.0);
        self.comments_tabs(ui, card);
        ui.separator();
        self.comments_list(ui, card);
    }

    /// Вкладки ленты по каналам (#2399; режима «все» нет с #2530):
    /// фильтр — всегда ровно один присутствующий канал; открытие
    /// карточки (или пустой/протухший фильтр) = первый таб.
    fn comments_tabs(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let tabs = comment_tab_kinds(card);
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

    /// Форма нового комментария (#2370): панель, подсказка, «Отправить».
    fn comment_form(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let attach_ctx = self.attach_ctx(crate::attach::AttachTarget::Comment);
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 190))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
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
                        attach_button: true,
                    },
                );
                ui.add_space(10.0);
                // Кнопка — в горизонтальном ряду: голый with_layout в
                // вертикали забирает весь остаток высоты скролла и
                // уносит кнопку вниз (проба #2370, высокий вьюпорт).
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can =
                            !self.comment_text.trim().is_empty() && !self.comment_attach.is_busy();
                        if crate::widgets::primary_button_enabled(ui, "Отправить", can, None, false)
                        {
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
                });
            });
    }

    /// Карточка одного комментария: иконка-глиф актора, автор, дата,
    /// тело и привязанные к комментарию вложения (C4 #2508).
    fn comment_item(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        c: &crate::api::CommentRow,
    ) {
        let (glyph, tint) = actor_glyph(&c.actor_kind);
        let mut reply = false;
        egui::Frame::new()
            .fill(theme::alpha(theme::SURFACE_LOW, 175))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                // Аватар слева, текст — колонкой у него (макет): тело
                // комментария выровнено по имени актора, не под аватар.
                ui.horizontal_top(|ui| {
                    // Квадратная аватарка 4px макета (S7 #2508) вместо
                    // кружка: глиф актора по центру бокса.
                    {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
                        let center = rect.center();
                        let painter = ui.painter();
                        painter.rect_filled(
                            rect,
                            egui::CornerRadius::same(4),
                            theme::alpha(tint, 24),
                        );
                        painter.rect_stroke(
                            rect,
                            egui::CornerRadius::same(4),
                            egui::Stroke::new(1.0, theme::alpha(tint, 160)),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            center,
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            egui::FontId::proportional(15.0),
                            tint,
                        );
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(actor_label(&c.actor_kind))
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
fn comment_tab_kinds(card: &crate::api::TaskCard) -> Vec<String> {
    let mut tabs: Vec<String> = Vec::new();
    for k in TAB_CHANNELS {
        if card.comments.iter().any(|c| c.channel_name() == *k) {
            tabs.push(k.to_string());
        }
    }
    let mut extra: Vec<String> = card
        .comments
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

/// Глиф и тинт актора для кружка комментария.
fn actor_glyph(kind: &str) -> (&'static str, egui::Color32) {
    match kind {
        "owner" => ("◆", theme::SKY),
        "developer" => ("■", theme::MINT),
        "design" => ("◆", theme::LAVENDER),
        "analyst" => ("▲", theme::SKY),
        "tester" => ("●", theme::MINT),
        "plan-reviewer" | "code-quality-reviewer" | "test-reviewer" => ("★", theme::LAVENDER),
        // «!» — alert-стиль системных событий (независим от шрифта).
        "system" => ("!", theme::ERROR),
        _ => ("●", theme::TEXT_DIM),
    }
}

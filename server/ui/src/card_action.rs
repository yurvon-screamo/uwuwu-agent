//! Верхний экшен-блок карточки (#2937): кнопки статуса, закрытия
//! и удаления над лентой комментариев. Выделено из `card.rs` по
//! объёму (ревью Common-4); причина читается сабмиттерами
//! `card_reason`.

use super::app::App;
use crate::app_board::status_label;
use crate::button::Btn;
use crate::card::{prev_of, status_of, transition_targets};
use crate::theme;
use egui::RichText;

impl App {
    /// Кнопка удаления/восстановления экшен-блока (#2937): удаление — инлайн-вооружение
    /// без окна; восстановление — как раньше, без причины.
    fn params_delete(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        field: &egui::Response,
    ) {
        if card.status == "Deleted" {
            if crate::widgets::text_button(ui, RichText::new("Восстановить").color(theme::MINT))
            {
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    format!("/api/tasks/{}/restore", card.number),
                    serde_json::json!({}),
                );
            }
            return;
        }
        if self.delete_armed == Some(card.number) {
            if Btn::new("Подтвердить удаление")
                .danger()
                .name("Подтвердить удаление")
                .show(ui)
                && self.action_free()
            {
                self.submit_delete_reason(card, field);
            }
        } else if crate::widgets::text_button(
            ui,
            RichText::new("Удалить").color(theme::alpha(theme::ERROR, 200)),
        ) && self.action_free()
        {
            self.delete_armed = Some(card.number);
        }
    }

    /// Статусное главное действие карточки (#2373, канон домена;
    /// живёт в верхнем экшен-блоке, #2937): каждая легальная
    /// следующая стадия — кнопка; невозможных кнопок нет.
    /// Из Needs attention — только в стадию-источник и через причину.
    /// «Закрыть» виден для этих статусов (список владельца #2373):
    /// чистый предикат — рендер в экшен-блоке после переходов.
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

    fn status_primary(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        field: &egui::Response,
    ) {
        use uwuwu_domain::{PrimaryAction, Status};
        let Some(from) = status_of(&card.status) else {
            return;
        };
        let depth = Self::depth_of(card);
        let prev = prev_of(card);
        let primary = Status::primary_action(from, card.direct, depth, prev);
        // NA без prev (#2409): одна залитая кнопка + пикер стадии
        // в экшен-блоке (#2937; прежде — внутри окна причины).
        if from == Status::NeedsAttention && prev.is_none() {
            // Без выбранной стадии кнопка недоступна и подсказка
            // называет причину (прежняя модалка держала подтверждение
            // недоступным молча — тихий no-op недопустим, ревью).
            let target = self.na_target_for(card.number);
            let chosen = !target.is_empty();
            if Btn::new("В работу").enabled(chosen).show(ui) && self.action_free() {
                self.delete_armed = None;
                self.submit_status_reason(card, &target, field);
            }
            if !chosen {
                ui.label(RichText::new("Сначала выберите стадию").color(theme::TEXT_DIM));
            }
            return;
        }
        for to in transition_targets(card) {
            let name = uwuwu_domain::Status::name(to);
            let label = status_label(name);
            let filled = primary == Some(PrimaryAction::GoTo(to));
            let clicked = if filled {
                Btn::new(label).show(ui)
            } else {
                Btn::new(label).ghost().show(ui)
            };
            if clicked && self.action_free() {
                self.delete_armed = None;
                // Причина из поля блока там, где домен её требует
                // (NA→источник, UserReview→InProgress, #2608).
                if Status::reason_required(from, to, prev) {
                    self.submit_status_reason(card, name, field);
                } else {
                    self.params_patch(card, serde_json::json!({ "status": name }));
                }
            }
        }
        // Done: возврат в работу — обычная кнопка, не залитая (#2608);
        // причина — из поля блока (#2937).
        if from == Status::Done
            && Btn::new("▷  Вернуть в работу").ghost().show(ui)
            && self.action_free()
        {
            self.delete_armed = None;
            self.submit_reason_post(card, "reopen", field);
        }
    }

    /// Верхний экшен-блок карточки (#2937 US-3): поле комментария с
    /// вложениями и отправкой, подсказки причины/вооружённого
    /// удаления, пикер NA-без-prev и ряд статус-кнопок — одна панель
    /// на всю ширину колонки (в 35%-колонке «ПАРАМЕТРОВ» ряд кнопок
    /// переносился в две строки, US-6).
    pub(crate) fn card_action_block(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        // Вооружение удаления и подсказка причины не переживают
        // смену карточки: возврат на прежнюю карточку не должен
        // внезапно удалять по черновику с другой карточки (ревью).
        if self.delete_armed.is_some_and(|n| n != card.number) {
            self.delete_armed = None;
        }
        if self.reason_hint_for.is_some_and(|n| n != card.number) {
            self.reason_hint_for = None;
        }
        crate::page::card_frame(theme::SURFACE_LOW).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let field_resp = self.comment_form(ui, card);
            if !self.comment_text.trim().is_empty() && self.reason_hint_for == Some(card.number) {
                self.reason_hint_for = None;
            }
            if self.reason_hint_for == Some(card.number) {
                ui.label(RichText::new("Напишите причину в поле выше").color(theme::ERROR));
            }
            if self.delete_armed == Some(card.number) {
                ui.label(
                    RichText::new("Причина удаления пишется в поле выше").color(theme::TEXT_DIM),
                );
            }
            ui.separator();
            ui.add_space(theme::SPACE_8);
            let na_without_prev = status_of(&card.status)
                == Some(uwuwu_domain::Status::NeedsAttention)
                && prev_of(card).is_none();
            if na_without_prev {
                let mut target = self.na_target_for(card.number);
                Self::reason_picker(ui, &mut target, card.direct, &card.depth);
                self.na_target = Some((card.number, target));
                ui.add_space(theme::SPACE_8);
            }
            ui.horizontal_wrapped(|ui| {
                self.status_primary(ui, card, &field_resp);
                if Self::show_close(card) {
                    ui.add_space(theme::SPACE_6);
                    self.close_button(ui, card, Self::close_filled(card), &field_resp);
                }
                ui.add_space(theme::SPACE_6);
                self.params_delete(ui, card, &field_resp);
            });
        });
        ui.add_space(theme::SPACE_12);
    }
}

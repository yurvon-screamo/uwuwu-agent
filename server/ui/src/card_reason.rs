//! Причина статус-действий карточки из поля экшен-блока (#2937):
//! сабмиттеры пейлоадов прежней модалки причины без самой модалки.
//! Выделено из `card.rs` по объёму (ревью Common-4).

use super::app::{App, SaveKind};
use crate::button::Btn;

impl App {
    /// Экшен-блок свободен для нового действия: нет полётного
    /// сохранения и нет полётной отправки комментария (#2937 ревью).
    pub(crate) fn action_free(&self) -> bool {
        self.save_pending.is_none() && !self.awaiting_comment
    }

    /// Выбранная стадия пикера NA для этой карточки (#2937).
    pub(crate) fn na_target_for(&self, number: i64) -> String {
        self.na_target
            .as_ref()
            .filter(|(n, _)| *n == number)
            .map(|(_, t)| t.clone())
            .unwrap_or_default()
    }

    /// Причина из поля экшен-блока (#2937 US-3): пустая — подсказка
    /// «Напишите причину в поле выше» + фокус в поле, запроса нет.
    /// Непустая — пейлоад + полётное состояние (очистка по Done(Ok)).
    fn reason_or_hint(
        &mut self,
        card: &crate::api::TaskCard,
        field: &egui::Response,
    ) -> Option<String> {
        let reason = self.comment_text.clone();
        if reason.trim().is_empty() {
            self.reason_hint_for = Some(card.number);
            field.request_focus();
            return None;
        }
        self.reason_hint_for = None;
        Some(reason)
    }

    fn attach_ids_payload(&self, mut payload: serde_json::Value) -> serde_json::Value {
        let ids = self.comment_attach.ids();
        if !ids.is_empty() {
            payload["attachment_ids"] = serde_json::json!(ids);
        }
        payload
    }

    /// Статус-переход с причиной: PATCH {status, owner_answer}.
    pub(crate) fn submit_status_reason(
        &mut self,
        card: &crate::api::TaskCard,
        target: &str,
        field: &egui::Response,
    ) {
        let Some(reason) = self.reason_or_hint(card, field) else {
            return;
        };
        self.save_pending = Some(SaveKind::CardAction);
        self.pending_card_action = Some(false);
        let payload = self.attach_ids_payload(serde_json::json!({
            "status": target,
            "owner_answer": reason,
        }));
        self.api.spawn_send(
            self.tx(),
            "PATCH".into(),
            format!("/api/tasks/{}", card.number),
            payload,
        );
    }

    /// Вложенный POST с причиной (reopen/close пустой строки).
    pub(crate) fn submit_reason_post(
        &mut self,
        card: &crate::api::TaskCard,
        action: &str,
        field: &egui::Response,
    ) {
        let Some(reason) = self.reason_or_hint(card, field) else {
            return;
        };
        self.save_pending = Some(SaveKind::CardAction);
        self.pending_card_action = Some(false);
        let payload = self.attach_ids_payload(serde_json::json!({ "reason": reason }));
        self.api.spawn_send(
            self.tx(),
            "POST".into(),
            format!("/api/tasks/{}/{action}", card.number),
            payload,
        );
    }

    /// Удаление с причиной из поля: DELETE {reason}; вооружение
    /// снимается при успешной постановке в полёт.
    pub(crate) fn submit_delete_reason(
        &mut self,
        card: &crate::api::TaskCard,
        field: &egui::Response,
    ) {
        let Some(reason) = self.reason_or_hint(card, field) else {
            return;
        };
        self.delete_armed = None;
        self.save_pending = Some(SaveKind::CardAction);
        self.pending_card_action = Some(true);
        let payload = self.attach_ids_payload(serde_json::json!({ "reason": reason }));
        self.api.spawn_send(
            self.tx(),
            "DELETE".into(),
            format!("/api/tasks/{}", card.number),
            payload,
        );
    }

    pub(crate) fn close_button(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::api::TaskCard,
        filled: bool,
        field: &egui::Response,
    ) {
        // #2608: залитое «Закрыть» — только когда домен называет его
        // primary (UserReview); иначе прежняя контурная кнопка.
        let clicked = if filled {
            Btn::new("◎  Закрыть").name("Закрыть").show(ui)
        } else {
            Btn::new("◎  Закрыть")
                .danger_outline()
                .name("Закрыть")
                .show(ui)
        };
        if clicked && self.action_free() {
            self.delete_armed = None;
            // #2587/#2937: пустая pre-dev строка (нет Branch, нет
            // PR-ячейки, пуст результат) молча в Done не закроется —
            // гард #2497 отказывает с рецептом «Close with a reason»:
            // причина из поля экшен-блока, потом POST /close с ней.
            // Непустым строкам — сразу с пустой причиной (#2373).
            let empty_row = card.branch.as_deref().is_none_or(|b| b.trim().is_empty())
                && card.pr.as_deref().is_none_or(|p| p.trim().is_empty())
                && card.result.trim().is_empty();
            // Директ-строку из Review закрывает сам владелец (uwuwu#3572):
            // его нажатие — объяснение, причина не требуется.
            let empty_row = empty_row && !card.direct;
            if empty_row {
                self.submit_reason_post(card, "close", field);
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
}

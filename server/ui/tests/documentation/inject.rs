//! Инъекции серверных ответов для состояний, которые клик сам не
//! производит: ответ карточки и исход сохранения идут через тот же
//! канал `Msg`, что и боевой wire (#2371). Неизвестное имя — паника.

use crate::common::{task_card, UiTest};
use uwuwu_ui::api::Msg;

pub fn apply(name: &str, ui: &mut UiTest) {
    match name {
        "card-response" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI");
            card.statement = "Постановка из ответа сервера".into();
            card.result = "Итог из ответа сервера".into();
            ui.inject(Msg::Card(Box::new(card)));
        }
        "save-error" => ui.inject(Msg::Done(Err("сервер недоступен".into()))),
        "save-ok" => ui.inject(Msg::Done(Ok(serde_json::json!({})))),
        // #2415: дубль имени устройства — серверный 409 с его же
        // текстом; модалка показывает причину внутри окна.
        "device-duplicate-error" => ui.inject(Msg::Done(Err(
            "HTTP 409: {\"error\":\"Устройство с таким именем уже подключено.\"}".into(),
        ))),
        // #2415: отключение уже снято другим клиентом — серверный
        // 404; подтверждение показывает причину внутри окна и
        // остаётся открытым.
        "device-disconnect-error" => ui.inject(Msg::Done(Err(
            "HTTP 404: {\"error\":\"устройство не найдено\"}".into(),
        ))),
        // #2416: успешный вход уводит в список проектов; 401 из
        // workspace — на экран логина (центральный контур C2).
        "login-ok" => ui.inject(Msg::Login(Ok(()))),
        // #2416: выход моком только записан; ответ транспорта —
        // Msg::LoggedOut по тому же каналу, что боевой wire.
        "logged-out" => ui.inject(Msg::LoggedOut),
        "unauthorized" => ui.inject(Msg::Done(Err("HTTP 401: unauthorized".into()))),
        other => panic!("неизвестное состояние {other}"),
    }
}

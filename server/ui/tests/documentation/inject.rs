//! Инъекции серверных ответов для состояний, которые клик сам не
//! производит: ответ карточки и исход сохранения идут через тот же
//! канал `Msg`, что и боевой wire (#2371). Неизвестное имя — паника.

use crate::common::{task_card, UiTest};
use uwuwu_ui::api::Msg;
use uwuwu_ui::wiki::WikiCtx;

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
        // #2414: ответы вики-эндпоинтов тем же каналом, что боевой wire;
        // теги контекста и префикса — как в транспортах (ревью Common-1).
        "wiki-list" => ui.inject(Msg::WikiList(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            Ok(vec![
                "Projects/uwuwu/Guide/intro".into(),
                "Projects/uwuwu/Alpha".into(),
            ]),
        )),
        // Ответ списка Документации, пришедший на экран Опыта: применяется
        // только к своему контексту, экран Опыта не трогает.
        "wiki-list-docs" => ui.inject(Msg::WikiList(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            Ok(vec!["Projects/uwuwu/Guide/intro".into()]),
        )),
        "wiki-doc" => ui.inject(Msg::WikiDoc(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            "Projects/uwuwu/Alpha".into(),
            Ok(uwuwu_ui::wiki::WikiDoc {
                slug: "Projects/uwuwu/Alpha".into(),
                title: "Введение в контур".into(),
                updated: "2026-12-13T10:20:00+09:00".into(),
                body: "Текст из ответа сервера.".into(),
                blob_sha: "sha-1".into(),
            }),
        )),
        "wiki-saved" => ui.inject(Msg::WikiSaved(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            Ok(uwuwu_ui::api::WikiSaveOutcome {
                slug: "Projects/uwuwu/Guide/intro".into(),
                warning: None,
            }),
        )),
        "wiki-save-conflict" => ui.inject(Msg::WikiSaved(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            Err("HTTP 409: {\"error\":\"doc изменился\" }".into()),
        )),
        "wiki-deleted" => ui.inject(Msg::WikiDeleted(
            WikiCtx::Docs,
            "Projects/uwuwu".into(),
            Ok("Projects/uwuwu/Guide/intro".into()),
        )),
        "wiki-deleted-exp" => ui.inject(Msg::WikiDeleted(
            WikiCtx::Experience,
            "Experience".into(),
            Ok("Experience/Note".into()),
        )),
        other => panic!("неизвестное состояние {other}"),
    }
}

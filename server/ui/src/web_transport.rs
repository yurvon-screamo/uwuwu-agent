//! Wasm-транспорт REST-клиента (#2362): fetch через web-sys в
//! spawn_local, ответы — тем же каналом Msg в egui-цикл, что и натив.
//! Кука не выставляется вручную и не может: браузер шлёт SameOrigin сам.

#![cfg(target_arch = "wasm32")]

use crate::api::{
    login_error_text, parse_board, parse_card, parse_crons, parse_goals, parse_projects, Api, Msg,
};
use serde_json::Value;
use std::future::Future;
use std::sync::mpsc::Sender;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{RequestInit, RequestMode, Response};

fn js_err(e: wasm_bindgen::JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

async fn request(
    api: &Api,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let window = web_sys::window().ok_or("нет window")?;
    let url = format!("{}{path}", api.base.trim_end_matches('/'));
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    if let Some(b) = &body {
        let headers = web_sys::Headers::new().map_err(js_err)?;
        headers
            .set("Content-Type", "application/json")
            .map_err(js_err)?;
        init.set_headers(&headers);
        init.set_body(&wasm_bindgen::JsValue::from_str(&b.to_string()));
    }
    let promise = window.fetch_with_str_and_init(&url, &init);
    let resp_js = JsFuture::from(promise).await.map_err(js_err)?;
    let resp: Response = resp_js.dyn_into().map_err(|_| "ответ не Response")?;
    let status = resp.status();
    let text_js = JsFuture::from(resp.text().map_err(js_err)?)
        .await
        .map_err(js_err)?;
    let text = text_js.as_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {text}"));
    }
    if text.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn go<F>(tx: Sender<Msg>, fut: F)
where
    F: Future<Output = Msg> + 'static,
{
    spawn_local(async move {
        let msg = fut.await;
        let _ = tx.send(msg);
    });
}

impl Api {
    pub fn spawn_projects(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", "/api/projects", None).await {
                Ok(v) => Msg::Projects(parse_projects(&v)),
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_board(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &format!("/api/projects/{project}/board"), None).await {
                Ok(v) => match parse_board(&v) {
                    Ok(rows) => Msg::Board(rows),
                    Err(e) => Msg::Done(Err(e)),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_card(&self, tx: Sender<Msg>, number: i64) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &format!("/api/tasks/{number}"), None).await {
                Ok(v) => match parse_card(&v) {
                    Ok(card) => Msg::Card(Box::new(card)),
                    Err(e) => Msg::Done(Err(e)),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_goals(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &format!("/api/projects/{project}/goals"), None).await {
                Ok(v) => match parse_goals(&v) {
                    Ok(rows) => Msg::Goals(rows),
                    Err(e) => Msg::Done(Err(e)),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_crons(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", "/api/crons", None).await {
                Ok(v) => match parse_crons(&v) {
                    Ok(rows) => Msg::Crons(rows),
                    Err(e) => Msg::Done(Err(e)),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, method: String, path: String, body: Value) {
        let api = self.clone();
        go(tx, async move {
            Msg::Done(request(&api, &method, &path, Some(body)).await)
        });
    }

    /// Вход (#2416): JSON POST /login той же кукой гейта; ошибка —
    /// человеческий текст для экрана входа, не HTTP-строка.
    pub fn spawn_login(&self, tx: Sender<Msg>, password: String) {
        let api = self.clone();
        go(tx, async move {
            let body = serde_json::json!({ "password": password });
            match request(&api, "POST", "/login", Some(body)).await {
                Ok(_) => Msg::Login(Ok(())),
                Err(e) => Msg::Login(Err(login_error_text(&e))),
            }
        });
    }

    /// Выход (#2416): сброс куки на сервере; экран логина — в любом
    /// случае (локально кука уже мертва для fetch после Max-Age=0,
    /// а при недоступном сервере очистка полей важнее репортов).
    pub fn spawn_logout(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            let _ = request(&api, "POST", "/logout", Some(serde_json::json!({}))).await;
            Msg::LoggedOut
        });
    }
}

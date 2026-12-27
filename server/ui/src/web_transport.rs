//! Wasm-транспорт REST-клиента (#2362): fetch через web-sys в
//! spawn_local, ответы — тем же каналом Msg в egui-цикл, что и натив.
//! Кука не выставляется вручную и не может: браузер шлёт SameOrigin сам.

#![cfg(target_arch = "wasm32")]

use crate::api::{
    login_error_text, parse_board, parse_card, parse_connections, parse_crons, parse_devices,
    parse_goals, parse_projects, parse_public_doc, parse_public_list, parse_secret_reveal,
    parse_secrets, parse_wiki_doc, parse_wiki_list, parse_wiki_saved, public_doc_path,
    public_list_path, secrets_list_path, secrets_reveal_path, wiki_doc_path, wiki_list_path, Api,
    AttachReceipt, Msg,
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

    pub fn spawn_crons(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &format!("/api/crons?project={project}"), None).await {
                Ok(v) => match parse_crons(&v) {
                    Ok(rows) => Msg::Crons(rows),
                    Err(e) => Msg::Done(Err(e)),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_devices(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", "/api/devices", None).await {
                Ok(v) => match parse_devices(&v) {
                    Ok(rows) => Msg::Devices(rows),
                    Err(e) => Msg::DevicesFailed(e),
                },
                Err(e) => Msg::DevicesFailed(e),
            }
        });
    }

    pub fn spawn_spawn_settings(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", "/api/spawn-settings", None).await {
                Ok(v) => match serde_json::from_value(v) {
                    Ok(data) => Msg::SpawnSettings(data),
                    Err(e) => Msg::SpawnSettingsFailed(format!("spawn-settings: {e}")),
                },
                Err(e) => Msg::SpawnSettingsFailed(e),
            }
        });
    }

    pub fn spawn_connections(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", "/api/oauth-clients", None).await {
                Ok(v) => match parse_connections(&v) {
                    Ok(rows) => Msg::Connections(rows),
                    Err(e) => Msg::ConnectionsFailed(e),
                },
                Err(e) => Msg::ConnectionsFailed(e),
            }
        });
    }

    /// Регистрация подключения (#2375): успех — секрет каналом
    /// Registered; ошибка — Done(Err) с save_pending-контуром модалки.
    pub fn spawn_register_connection(&self, tx: Sender<Msg>, body: Value) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "POST", "/api/oauth-clients", Some(body)).await {
                Ok(v) => Msg::Registered {
                    client_id: v["client_id"].as_str().unwrap_or_default().to_string(),
                    client_secret: v["client_secret"].as_str().unwrap_or_default().to_string(),
                },
                Err(e) => Msg::Done(Err(e)),
            }
        });
    }

    pub fn spawn_secrets(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &secrets_list_path(&project), None).await {
                Ok(v) => match parse_secrets(&v) {
                    Ok(rows) => Msg::Secrets(rows),
                    Err(e) => Msg::SecretsFailed(e),
                },
                Err(e) => Msg::SecretsFailed(e),
            }
        });
    }

    pub fn spawn_secret_reveal(&self, tx: Sender<Msg>, project: String, key: String) {
        let api = self.clone();
        let key_for_msg = key.clone();
        go(tx, async move {
            let value = match request(&api, "GET", &secrets_reveal_path(&project, &key), None).await
            {
                Ok(v) => parse_secret_reveal(&v),
                Err(e) => Err(e),
            };
            Msg::SecretRevealed {
                project,
                key: key_for_msg,
                value,
            }
        });
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, method: String, path: String, body: Value) {
        let api = self.clone();
        go(tx, async move {
            Msg::Done(request(&api, &method, &path, Some(body)).await)
        });
    }

    /// Upload вложения сырыми байтами (#2374): тело запроса — файл
    /// целиком, ответ JSON квитанции целиком в AttachDone.
    pub fn spawn_upload(&self, tx: Sender<Msg>, job: crate::api::UploadJob) {
        let crate::api::UploadJob {
            token,
            field,
            name,
            bytes,
            task,
            project,
        } = job;
        let api = self.clone();
        let path = crate::api::upload_path(&name, task, &project);
        go(tx, async move {
            let result = match request_bytes(&api, &path, &bytes).await {
                Ok(v) => Ok(AttachReceipt {
                    id: v["id"].as_str().unwrap_or_default().to_string(),
                    url: v["url"].as_str().unwrap_or_default().to_string(),
                    filename: v["filename"].as_str().unwrap_or(&name).to_string(),
                }),
                Err(e) => Err(e),
            };
            Msg::AttachDone {
                token,
                field,
                name,
                result,
            }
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

    /// Список слагов префикса вики (#2414).
    pub fn spawn_wiki_list(&self, tx: Sender<Msg>, ctx: crate::wiki::WikiCtx, prefix: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &wiki_list_path(&prefix), None).await {
                Ok(v) => Msg::WikiList(ctx, prefix.clone(), Ok(parse_wiki_list(&v))),
                Err(e) => Msg::WikiList(ctx, prefix.clone(), Err(e)),
            }
        });
    }

    pub fn spawn_wiki_doc(
        &self,
        tx: Sender<Msg>,
        ctx: crate::wiki::WikiCtx,
        prefix: String,
        slug: String,
    ) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &wiki_doc_path(&slug), None).await {
                Ok(v) => Msg::WikiDoc(ctx, prefix.clone(), slug.clone(), parse_wiki_doc(&v)),
                Err(e) => Msg::WikiDoc(ctx, prefix.clone(), slug.clone(), Err(e)),
            }
        });
    }

    pub fn spawn_wiki_save(
        &self,
        tx: Sender<Msg>,
        ctx: crate::wiki::WikiCtx,
        prefix: String,
        slug: String,
        body: Value,
    ) {
        let api = self.clone();
        go(tx, async move {
            let path = wiki_doc_path(&slug);
            match request(&api, "PUT", &path, Some(body)).await {
                Ok(v) => Msg::WikiSaved(ctx, prefix.clone(), Ok(parse_wiki_saved(&v))),
                Err(e) => Msg::WikiSaved(ctx, prefix.clone(), Err(e)),
            }
        });
    }

    /// Публичный список гайда (#2446): без гейта, ошибка — своим каналом.
    pub fn spawn_public_list(&self, tx: Sender<Msg>) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &public_list_path(), None).await {
                Ok(v) => Msg::PublicList(Ok(parse_public_list(&v))),
                Err(e) => Msg::PublicList(Err(e)),
            }
        });
    }

    pub fn spawn_public_doc(&self, tx: Sender<Msg>, slug: String) {
        let api = self.clone();
        go(tx, async move {
            match request(&api, "GET", &public_doc_path(&slug), None).await {
                Ok(v) => Msg::PublicDoc(slug.clone(), parse_public_doc(&v)),
                Err(e) => Msg::PublicDoc(slug.clone(), Err(e)),
            }
        });
    }

    /// Удаление: DELETE с телом {expected_sha} (Low-2 плана #2414).
    pub fn spawn_wiki_delete(
        &self,
        tx: Sender<Msg>,
        ctx: crate::wiki::WikiCtx,
        prefix: String,
        slug: String,
        expected_sha: String,
    ) {
        let api = self.clone();
        go(tx, async move {
            let path = wiki_doc_path(&slug);
            let body = serde_json::json!({ "expected_sha": expected_sha });
            match request(&api, "DELETE", &path, Some(body)).await {
                Ok(_) => Msg::WikiDeleted(ctx, prefix.clone(), Ok(slug)),
                Err(e) => Msg::WikiDeleted(ctx, prefix.clone(), Err(e)),
            }
        });
    }
}

/// Origin окна для абсолютных URL вложений (#2374); нет window — пусто.
pub fn origin() -> String {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default()
}

/// Сырой POST байтов файла: тот же fetch-канал, что JSON-запросы.
async fn request_bytes(api: &Api, path: &str, bytes: &[u8]) -> Result<Value, String> {
    let window = web_sys::window().ok_or("нет window")?;
    let url = format!("{}{path}", api.base.trim_end_matches('/'));
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_mode(RequestMode::SameOrigin);
    let headers = web_sys::Headers::new().map_err(js_err)?;
    headers
        .set("Content-Type", "application/octet-stream")
        .map_err(js_err)?;
    init.set_headers(&headers);
    let body = js_sys::Uint8Array::from(bytes);
    init.set_body(&body);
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
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Чтение файла в AttachFile: arrayBuffer через тот же spawn-канал.
fn read_file(tx: Sender<Msg>, file: web_sys::File) {
    let name = file.name();
    spawn_local(async move {
        let sent = match JsFuture::from(file.array_buffer()).await {
            Ok(v) => {
                let bytes = js_sys::Uint8Array::new(&v).to_vec();
                tx.send(Msg::AttachFile { name, bytes }).is_ok()
            }
            Err(e) => tx
                .send(Msg::AttachDone {
                    token: 0,
                    field: "comment",
                    name,
                    result: Err(js_err(e)),
                })
                .is_ok(),
        };
        let _ = sent;
    });
}

fn files_of(list: &web_sys::FileList, tx: &Sender<Msg>) {
    for i in 0..list.length() {
        if let Some(file) = list.item(i) {
            read_file(tx.clone(), file);
        }
    }
}

/// Собственный paste-слушатель (#2374): egui paste на wasm файлов не
/// несёт — файлы clipboardData уходят в очередь App один раз при старте.
pub fn install_paste_listener(tx: Sender<Msg>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let callback = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
        let Ok(ev) = event.dyn_into::<web_sys::ClipboardEvent>() else {
            return;
        };
        let Some(data) = ev.clipboard_data() else {
            return;
        };
        let Some(files) = data.files() else {
            return;
        };
        files_of(&files, &tx);
    }) as Box<dyn FnMut(web_sys::Event)>);
    let _ = window.add_event_listener_with_callback("paste", callback.as_ref().unchecked_ref());
    callback.forget();
}

/// Скрытый `<input type=file multiple>`: выбор файлов пикером браузера
/// уходит тем же каналом, что paste (#2374).
pub fn open_file_picker(tx: Sender<Msg>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Ok(element) = document.create_element("input") else {
        return;
    };
    let input: web_sys::HtmlInputElement = match element.dyn_into() {
        Ok(input) => input,
        Err(_) => return,
    };
    input.set_type("file");
    input.set_multiple(true);
    let _ = input.set_attribute("style", "display:none");
    let listener_tx = tx.clone();
    let input_cb = input.clone();
    let callback = wasm_bindgen::closure::Closure::wrap(Box::new(move |_event: web_sys::Event| {
        if let Some(files) = input_cb.files() {
            files_of(&files, &listener_tx);
        }
    }) as Box<dyn FnMut(web_sys::Event)>);
    let _ = input.add_event_listener_with_callback("change", callback.as_ref().unchecked_ref());
    callback.forget();
    if let Some(body) = document.body() {
        let _ = body.append_child(&input);
    }
    input.click();
}

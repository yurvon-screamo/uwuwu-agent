//! REST-клиент интерфейса (#1531 С7, wasm в сервере — #2362): транспорт
//! один — wasm fetch через web-sys (`web_transport`), ответы каналом
//! в egui-цикл. Десктопный нативный клиент вырезан (#2363): под native
//! target остались заглушки spawn_* для тестов либы.

use serde::Deserialize;
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Api {
    // Читает только wasm-транспорт; натив (тесты) адрес не использует.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) base: String,
    // Записывающий мок (#2371): Some только у debug_mock под native.
    #[allow(dead_code)]
    pub(crate) mock: Option<Arc<Mutex<Vec<MockRequest>>>>,
}

/// Один записанный запрос мока (#2371): метод, путь и тело дословно,
/// как их отдал бы prod-код wasm-транспорту.
#[derive(Debug, Clone, PartialEq)]
pub struct MockRequest {
    pub method: String,
    pub path: String,
    pub body: Value,
}

/// Ручка мока для тестов (#2371): чтение записи и её очистка.
#[derive(Clone)]
pub struct MockHandle {
    inner: Arc<Mutex<Vec<MockRequest>>>,
}

impl MockHandle {
    pub fn requests(&self) -> Vec<MockRequest> {
        self.inner
            .lock()
            .expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой")
            .clone()
    }

    pub fn clear(&self) {
        self.inner
            .lock()
            .expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой")
            .clear();
    }
}

pub enum Msg {
    Projects(Vec<ProjectRow>),
    Board(Vec<TaskRow>),
    Card(Box<TaskCard>),
    Goals(Vec<GoalRow>),
    Crons(Vec<CronRow>),
    Done(Result<Value, String>),
    /// Ответ экрана входа (#2416): Err — человеческий текст ошибки
    /// для формы, не статус-строка workspace.
    Login(Result<(), String>),
    /// Выход выполнен (#2416): экран логина, поля очищены.
    LoggedOut,
}

/// Строка общего списка проектов (#2416): имя и описание с сервера
/// (у конфиг-проектов описание пустое до реестра #2424).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProjectRow {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

impl ProjectRow {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            description: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskRow {
    pub number: i64,
    pub title: String,
    pub status: String,
    pub stage_slot: Option<String>,
    pub kind: Option<String>,
    pub priority: String,
    pub complexity: String,
    pub depth: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommentRow {
    pub id: i64,
    pub actor_kind: String,
    pub actor_ref: Option<String>,
    pub body: String,
    pub reply_to: Option<i64>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionRow {
    pub slot: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskCard {
    pub number: i64,
    pub project: String,
    pub title: String,
    pub status: String,
    pub kind: Option<String>,
    pub priority: String,
    pub complexity: String,
    pub depth: String,
    pub automerge: bool,
    pub direct: bool,
    pub branch: Option<String>,
    pub pr: Option<String>,
    pub prev_status: Option<String>,
    pub statement: String,
    pub result: String,
    pub comments: Vec<CommentRow>,
    pub sessions: Vec<SessionRow>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GoalRow {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CronRow {
    pub name: String,
    pub title: String,
    pub schedule: String,
    pub project: String,
    pub agent: Option<String>,
    pub last_fire_ms: Option<i64>,
    pub next_fire_ms: Option<i64>,
    pub body: String,
}

impl Api {
    pub fn new(base: String) -> Self {
        Self { base, mock: None }
    }
}

/// Native-заглушки (#2363): десктопного транспорта нет, UI живёт только
/// в браузере. Под native target либа нужна тестам (снапшот доски) —
/// spawn_* честно отвечают ошибкой в канал, как недоступный сервер.
#[cfg(not(target_arch = "wasm32"))]
impl Api {
    fn stub(tx: Sender<Msg>) {
        let _ = tx.send(Msg::Done(Err(
            "native transport removed (#2363): интерфейс работает только в браузере".into(),
        )));
    }

    /// Тестовый мок (#2371): запросы записываются в `MockHandle` и
    /// молчат — ответы тест инжектит в канал `Msg` сам. Честная
    /// Err-заглушка `Api::new` для этого не годится: она съедает ожидание
    /// сохранения раньше инъекции успеха. Пути читающих вызовов
    /// повторяют синтезированные пути wasm-транспорта дословно.
    pub fn debug_mock() -> (Api, MockHandle) {
        let inner = Arc::new(Mutex::new(Vec::new()));
        let api = Self {
            base: String::new(),
            mock: Some(inner.clone()),
        };
        (api, MockHandle { inner })
    }

    fn record(&self, method: &str, path: String, body: Value) -> bool {
        match &self.mock {
            Some(log) => {
                log.lock().expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой").push(MockRequest {
                    method: method.into(),
                    path,
                    body,
                });
                true
            }
            None => false,
        }
    }

    pub fn spawn_projects(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/projects".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_board(&self, tx: Sender<Msg>, project: String) {
        if !self.record("GET", format!("/api/projects/{project}/board"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_card(&self, tx: Sender<Msg>, number: i64) {
        if !self.record("GET", format!("/api/tasks/{number}"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_goals(&self, tx: Sender<Msg>, project: String) {
        if !self.record("GET", format!("/api/projects/{project}/goals"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_crons(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/crons".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, method: String, path: String, body: Value) {
        if !self.record(&method, path, body) {
            Self::stub(tx);
        }
    }

    /// Вход из экрана логина (#2416): мок записывает запрос как
    /// wasm-транспорт, ответ инжектит тест каналом Msg::Login.
    pub fn spawn_login(&self, tx: Sender<Msg>, password: String) {
        if !self.record(
            "POST",
            "/login".into(),
            serde_json::json!({ "password": password }),
        ) {
            let _ = tx.send(Msg::Login(Err(
                "native transport removed (#2363): интерфейс работает только в браузере".into(),
            )));
        }
    }

    pub fn spawn_logout(&self, tx: Sender<Msg>) {
        if !self.record("POST", "/logout".into(), serde_json::json!({})) {
            let _ = tx.send(Msg::LoggedOut);
        }
    }
}

/// Разборы ответов REST: единственный потребитель — wasm-транспорт.
pub fn parse_projects(v: &Value) -> Vec<ProjectRow> {
    v["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?;
                    Some(ProjectRow {
                        name: name.to_string(),
                        description: p["description"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Человеческий текст ошибки входа (#2416): транспорт отдаёт ошибку
/// строкой `HTTP <status>: <тело>`; экран входа показывает поле
/// `error` JSON-тела сервера, для известных статусов — свою
/// формулировку, иначе сырую строку.
pub fn login_error_text(err: &str) -> String {
    let status: u32 = err
        .strip_prefix("HTTP ")
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.trim_end_matches(':').parse().ok())
        .unwrap_or(0);
    let body = err.split_once(": ").map(|x| x.1).unwrap_or("");
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(e) = v["error"].as_str() {
            if status == 429 {
                return "Слишком много попыток входа. Повторите позже.".into();
            }
            return e.to_string();
        }
    }
    match status {
        401 => "Неверный пароль".into(),
        429 => "Слишком много попыток входа. Повторите позже.".into(),
        503 => "Логин на этом сервере не настроен.".into(),
        0 => err.to_string(),
        _ => format!("Ошибка входа (HTTP {status})"),
    }
}

pub fn parse_board(v: &Value) -> Result<Vec<TaskRow>, String> {
    serde_json::from_value(v["tasks"].clone()).map_err(|e| format!("board: {e}"))
}

pub fn parse_card(v: &Value) -> Result<TaskCard, String> {
    serde_json::from_value(v.clone()).map_err(|e| e.to_string())
}

pub fn parse_goals(v: &Value) -> Result<Vec<GoalRow>, String> {
    serde_json::from_value(v["goals"].clone()).map_err(|e| format!("goals: {e}"))
}

pub fn parse_crons(v: &Value) -> Result<Vec<CronRow>, String> {
    serde_json::from_value(v["crons"].clone()).map_err(|e| format!("crons: {e}"))
}

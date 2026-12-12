//! REST-клиент интерфейса (#1531 С7, wasm в сервере — #2362): транспорт
//! один — wasm fetch через web-sys (`web_transport`), ответы каналом
//! в egui-цикл. Десктопный нативный клиент вырезан (#2363): под native
//! target остались заглушки spawn_* для тестов либы.

use serde::Deserialize;
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::Sender;

#[derive(Clone)]
pub struct Api {
    // Читает только wasm-транспорт; натив (тесты) адрес не использует.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) base: String,
}

pub enum Msg {
    Projects(Vec<String>),
    Board(Vec<TaskRow>),
    Card(Box<TaskCard>),
    Goals(Vec<GoalRow>),
    Crons(Vec<CronRow>),
    Done(Result<Value, String>),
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
        Self { base }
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

    pub fn spawn_projects(&self, tx: Sender<Msg>) {
        Self::stub(tx);
    }

    pub fn spawn_board(&self, tx: Sender<Msg>, _project: String) {
        Self::stub(tx);
    }

    pub fn spawn_card(&self, tx: Sender<Msg>, _number: i64) {
        Self::stub(tx);
    }

    pub fn spawn_goals(&self, tx: Sender<Msg>, _project: String) {
        Self::stub(tx);
    }

    pub fn spawn_crons(&self, tx: Sender<Msg>) {
        Self::stub(tx);
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, _method: String, _path: String, _body: Value) {
        Self::stub(tx);
    }
}

/// Разборы ответов REST: единственный потребитель — wasm-транспорт.
pub fn parse_projects(v: &Value) -> Vec<String> {
    v["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["name"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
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

//! REST-клиент интерфейса (#1531 С7): native blocking reqwest в фоновом
//! потоке, ответы — каналом в egui-цикл. Wasm-транспорт — следующим шагом.

use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::mpsc::Sender;

#[derive(Clone)]
pub struct Api {
    base: String,
    token: String,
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
    pub body: String,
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
    pub fn new(base: String, token: String) -> Self {
        Self { base, token }
    }

    fn client(&self) -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .build()
            .expect("reqwest client")
    }

    fn auth_header(
        &self,
        req: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        // #2318 в мастере: статичный bearer снесён — нативный клиент ходит
        // только кукой oc_gate из env UWUWU_UI_URL/UI_TOKEN (oc_gate=<hash>).
        req.header("Cookie", &self.token)
    }

    fn get_json(&self, path: &str) -> Result<Value, String> {
        let url = format!("{}{path}", self.base.trim_end_matches('/'));
        let resp = self
            .auth_header(self.client().get(&url))
            .send()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("HTTP {status}: {text}"));
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    fn send_json(&self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        let url = format!("{}{path}", self.base.trim_end_matches('/'));
        let req = match method {
            "POST" => self.client().post(&url),
            "PATCH" => self.client().patch(&url),
            "DELETE" => self.client().delete(&url),
            _ => self.client().get(&url),
        };
        let resp = self
            .auth_header(req)
            .json(&body)
            .send()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("HTTP {status}: {text}"));
        }
        if text.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn spawn_projects(&self, tx: Sender<Msg>) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match api.fetch_projects() {
                Ok(list) => Msg::Projects(list),
                Err(e) => Msg::Done(Err(e)),
            });
        });
    }

    fn fetch_projects(&self) -> Result<Vec<String>, String> {
        let v = self.get_json("/api/projects")?;
        Ok(v["projects"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p["name"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn spawn_board(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match api.fetch_board(&project) {
                Ok(rows) => Msg::Board(rows),
                Err(e) => Msg::Done(Err(e)),
            });
        });
    }

    fn fetch_board(&self, project: &str) -> Result<Vec<TaskRow>, String> {
        let v = self.get_json(&format!("/api/projects/{project}/board"))?;
        serde_json::from_value(v["tasks"].clone()).map_err(|e| format!("board: {e}"))
    }

    pub fn spawn_card(&self, tx: Sender<Msg>, number: i64) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match api.get_json(&format!("/api/tasks/{number}")) {
                Ok(v) => match serde_json::from_value::<TaskCard>(v) {
                    Ok(card) => Msg::Card(Box::new(card)),
                    Err(e) => Msg::Done(Err(e.to_string())),
                },
                Err(e) => Msg::Done(Err(e)),
            });
        });
    }

    pub fn spawn_goals(&self, tx: Sender<Msg>, project: String) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(
                match api.get_json(&format!("/api/projects/{project}/goals")) {
                    Ok(v) => match serde_json::from_value(v["goals"].clone()) {
                        Ok(rows) => Msg::Goals(rows),
                        Err(e) => Msg::Done(Err(format!("goals: {e}"))),
                    },
                    Err(e) => Msg::Done(Err(e)),
                },
            );
        });
    }

    pub fn spawn_crons(&self, tx: Sender<Msg>) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match api.get_json("/api/crons") {
                Ok(v) => match serde_json::from_value(v["crons"].clone()) {
                    Ok(rows) => Msg::Crons(rows),
                    Err(e) => Msg::Done(Err(format!("crons: {e}"))),
                },
                Err(e) => Msg::Done(Err(e)),
            });
        });
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, method: String, path: String, body: Value) {
        let api = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Done(api.send_json(&method, &path, body)));
        });
    }
}

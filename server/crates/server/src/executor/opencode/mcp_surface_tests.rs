//! Пины актуализации поверхности MCP (#2658, ветка A): hash
//! детерминирован по набору имён; классификация перехода по
//! таблице плана; ensure — connect до connected, watermark только
//! после успеха перехода.

use super::*;
use super::{classify_transition_http, surface_hash, surface_hash_of};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uwuwu_usecase::McpSurfaceStore;

pub(super) struct FakeStore {
    pub(super) map: Mutex<HashMap<String, String>>,
}

impl McpSurfaceStore for FakeStore {
    fn mcp_surface_get(&self, base: &str, directory: &str) -> Option<String> {
        self.map
            .lock()
            .expect("fake lock")
            .get(&format!("{base}\t{directory}"))
            .cloned()
    }
    fn mcp_surface_set(&self, base: &str, directory: &str, hash: &str) {
        self.map
            .lock()
            .expect("fake lock")
            .insert(format!("{base}\t{directory}"), hash.to_string());
    }
    // Реестр мёртвых фейка (#2684): sentinel-ключ в той же карте —
    // конструкции тестов с полем map не трогаем.
    fn mcp_surface_dead_marked(&self, base: &str, directory: &str) -> bool {
        self.map
            .lock()
            .expect("fake lock")
            .contains_key(&format!("dead\t{base}\t{directory}"))
    }
    fn mcp_surface_dead_mark(&self, base: &str, directory: &str) {
        self.map
            .lock()
            .expect("fake lock")
            .insert(format!("dead\t{base}\t{directory}"), "1".into());
    }
    fn mcp_surface_dead_clear(&self, base: &str, directory: &str) {
        self.map
            .lock()
            .expect("fake lock")
            .remove(&format!("dead\t{base}\t{directory}"));
    }
    fn mcp_surface_dead_proven(&self, base: &str) -> bool {
        let prefix = format!("{base}\t");
        self.map
            .lock()
            .expect("fake lock")
            .keys()
            .any(|k| k.starts_with(&prefix))
    }
}

pub(super) fn stub(responses: Vec<(&'static str, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    stub_delayed(responses, 0)
}

/// Стаб с задержкой ответа (#2684, Low-12): медленный GET pits
/// условие потолка добора по времени — быстрый стаб маскирует
/// счётчик временем и обратно.
pub(super) fn stub_delayed(
    responses: Vec<(&'static str, String)>,
    delay_ms: u64,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let queue = Arc::new(Mutex::new(responses));
    let hits2 = hits.clone();
    std::thread::spawn(move || loop {
        let (status, body) = {
            let mut q = queue.lock().expect("queue lock");
            if q.is_empty() {
                return;
            }
            q.remove(0)
        };
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        use std::io::{Read, Write};
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let line = String::from_utf8_lossy(&buf[..n]);
        hits2
            .lock()
            .expect("hits lock")
            .push(line.lines().next().unwrap_or("").trim().to_string());
        if status != "DROP" {
            if delay_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            let resp = format!(
                "{status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}"), hits)
}

pub(super) const CONNECTED: &str = r#"{"location":{"directory":"/tmp/wd"},"data":[{"name":"uwuwu","status":{"status":"connected"}}]}"#;

pub(super) fn client(base: String, store: Arc<FakeStore>) -> OpencodeClient {
    OpencodeClient::new(base, "pw".into(), None).with_surface_store(store)
}

#[test]
fn surface_hash_is_set_based_and_sensitive() {
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        surface_hash_of(&names(&["b", "a"])),
        surface_hash_of(&names(&["a", "b"])),
        "порядок дескрипторов не значим — значим набор"
    );
    assert_ne!(
        surface_hash_of(&names(&["a", "b"])),
        surface_hash_of(&names(&["a", "c"])),
        "замена имени меняет поверхность"
    );
    assert!(
        surface_hash_of(&names(&["a", "b"])).starts_with("2:"),
        "префикс — счёт тулов для диагностики"
    );
    let live = surface_hash();
    let (count, _hex) = live.split_once(':').expect("формат count:hex");
    assert!(
        count.parse::<usize>().expect("count — число") > 0,
        "живой реестр не пуст: {live}"
    );
}

#[test]
fn transition_http_classification_matches_plan_table() {
    let code = |c: u16| reqwest::StatusCode::from_u16(c).unwrap();
    assert!(classify_transition_http(code(204), "mcp_connect").is_ok());
    for c in [400u16, 401, 404] {
        let err = classify_transition_http(code(c), "mcp_connect").unwrap_err();
        assert!(
            matches!(err, UsecaseError::Session(_)),
            "HTTP {c} — громкий Session, факт: {err}"
        );
    }
    let err = classify_transition_http(code(500), "mcp_connect").unwrap_err();
    assert!(err.is_mcp_preflight(), "HTTP 500 — hold, факт: {err}");
}

#[tokio::test]
async fn ensure_without_store_is_noop_without_http() {
    let client = OpencodeClient::new("http://127.0.0.1:1".into(), "pw".into(), None);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("noop"),
        uwuwu_usecase::McpSurfaceOutcome::Fresh
    );
}

#[tokio::test]
async fn ensure_stale_connects_polls_and_writes_watermark_once() {
    let (base, hits) = stub(vec![
        ("HTTP/1.1 204 No Content", String::new()),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("transition"),
        uwuwu_usecase::McpSurfaceOutcome::Transitioned,
        "stale без watermark — переход выполнен"
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            "POST /api/experimental/mcp/uwuwu/connect?location%5Bdirectory%5D=/tmp/wd HTTP/1.1",
            "GET /api/mcp?location%5Bdirectory%5D=/tmp/wd HTTP/1.1",
        ],
        "сначала connect, затем опрос connected"
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/wd"),
        Some(surface_hash()),
        "watermark записан после connected"
    );
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("fresh"),
        uwuwu_usecase::McpSurfaceOutcome::Fresh,
        "второй проход — поверхность свежая, без переходов"
    );
}

#[tokio::test]
async fn ensure_transition_404_is_loud_and_writes_nothing() {
    // #2684: connect 404 + подтверждающий GET 404 без единого
    // watermark базы (база не доказана) — громкий Session прежнего
    // класса, ни watermark, ни отметки.
    let (base, _hits) = stub(vec![
        ("HTTP/1.1 404 Not Found", "{}".into()),
        ("HTTP/1.1 404 Not Found", "{}".into()),
    ]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    let client = client(base.clone(), store.clone());
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "404 перехода — громкий Session, факт: {err}"
    );
    assert_eq!(store.mcp_surface_get(&base, "/tmp/wd"), None);
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

#[tokio::test]
async fn ensure_transition_500_and_drop_are_holds_without_watermark() {
    for first in ["HTTP/1.1 500 Internal Server Error", "DROP"] {
        let (base, _hits) = stub(vec![(first, "{}".into())]);
        let store = Arc::new(FakeStore {
            map: Mutex::new(HashMap::new()),
        });
        let client = client(base.clone(), store.clone());
        let err = client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .unwrap_err();
        assert!(
            err.is_mcp_preflight(),
            "{first} — McpPreflight-hold, факт: {err}"
        );
        assert_eq!(store.mcp_surface_get(&base, "/tmp/wd"), None);
    }
}

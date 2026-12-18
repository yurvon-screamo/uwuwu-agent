//! Пины префлайта спавна и персиста watermark поверхности MCP
//! (#2658, триггер 2 и хранение): свежая локация — без перехода;
//! stale — connect внутри префлайта до разрешения спавна; 404
//! перехода — громкий Session; терминальный статус после connect
//! не пишет watermark. Вынесено из mcp_surface_tests отдельным
//! файлом под файловый канон 200 строк.

use super::surface_hash;
use super::tests::{client, stub, FakeStore, CONNECTED};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uwuwu_usecase::{McpSurfaceStore, UsecaseError};

#[tokio::test]
async fn preflight_fresh_location_polls_status_only_without_connect() {
    // Ветка плана «локация свежая»: connected-статуса достаточно —
    // ни connect, ни повторного опроса после сверки watermark.
    let (base, hits) = stub(vec![("HTTP/1.1 200 OK", CONNECTED.into())]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    store.mcp_surface_set(&base, "/tmp/wd", &surface_hash());
    let client = client(base, store);
    client
        .mcp_preflight_op("/tmp/wd")
        .await
        .expect("свежая локация проходит префлайт");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        ["GET /api/mcp?location%5Bdirectory%5D=/tmp/wd HTTP/1.1"],
        "свежая локация: только проба статуса, переход не вызывается"
    );
}

#[tokio::test]
async fn preflight_stale_location_connects_before_spawn_is_allowed() {
    // Триггер 2 плана: префлайт после Connected сверяет watermark;
    // stale → connect → опрос connected → watermark, и только затем
    // префлайт разрешает спавн.
    let (base, hits) = stub(vec![
        ("HTTP/1.1 200 OK", CONNECTED.into()),
        ("HTTP/1.1 204 No Content", String::new()),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    let client = client(base.clone(), store.clone());
    client
        .mcp_preflight_op("/tmp/wd")
        .await
        .expect("stale-локация лечится переходом внутри префлайта");
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            "GET /api/mcp?location%5Bdirectory%5D=/tmp/wd HTTP/1.1",
            "POST /api/experimental/mcp/uwuwu/connect?location%5Bdirectory%5D=/tmp/wd HTTP/1.1",
            "GET /api/mcp?location%5Bdirectory%5D=/tmp/wd HTTP/1.1",
        ],
        "проба → переход → повторная проба, в этом порядке"
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/wd"),
        Some(surface_hash()),
        "watermark записан до разрешения спавна"
    );
}

#[tokio::test]
async fn preflight_stale_connect_404_is_loud_session_without_watermark() {
    // Класс ошибки плана: 404 перехода (устройство без experimental-
    // ручки) — громкий Session из префлайта; спавн не разрешается.
    // #2684: подтверждающий GET тоже 404, но префлайт-путь отметку
    // не пишет (запрет записи) — класс прежний: громкий Session.
    let (base, _hits) = stub(vec![
        ("HTTP/1.1 200 OK", CONNECTED.into()),
        ("HTTP/1.1 404 Not Found", "{}".into()),
        ("HTTP/1.1 404 Not Found", "{}".into()),
    ]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    let client = client(base.clone(), store.clone());
    let err = client.mcp_preflight_op("/tmp/wd").await.unwrap_err();
    assert!(
        matches!(err, UsecaseError::Session(_)),
        "404 перехода в префлайте — громкий Session, факт: {err}"
    );
    assert_eq!(store.mcp_surface_get(&base, "/tmp/wd"), None);
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

#[tokio::test]
async fn ensure_connect_ok_but_poll_terminal_writes_no_watermark() {
    // Пин второй половины класса ошибок плана: connect принят (204),
    // но статус не вернулся в connected (терминальный failed) —
    // watermark не пишется, исход — hold, повтор — следующий спавн.
    let failed = r#"{"data":[{"name":"uwuwu","status":{"status":"failed"}}]}"#;
    let (base, _hits) = stub(vec![
        ("HTTP/1.1 204 No Content", String::new()),
        ("HTTP/1.1 200 OK", failed.into()),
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
        err.is_mcp_preflight(),
        "терминальный статус после connect — hold, факт: {err}"
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/wd"),
        None,
        "ложный watermark после неуспешного poll запрещён"
    );
}

#[tokio::test]
async fn ensure_other_directory_watermark_does_not_satisfy_location() {
    // Watermark ключуется per (base, directory): запись другой локации
    // (sentinel — отличим от текущего хэша) не освобождает эту от перехода
    // и не перезаписывается переходом этой.
    let (base, _hits) = stub(vec![
        ("HTTP/1.1 204 No Content", String::new()),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    });
    store.mcp_surface_set(&base, "/tmp/other", "35:old");
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("переход для своей локации"),
        uwuwu_usecase::McpSurfaceOutcome::Transitioned,
        "чужая локация записана — своя всё равно stale"
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/other"),
        Some("35:old".to_string()),
        "запись соседней локации не тронута (sentinel не перезаписан)"
    );
}

/// Watermark переживает рестарт сервера: запись StateStore в секции
/// mcp_surface перечитывается load тем же ключом (base, directory);
/// чужие base/directory не совпадают.
#[test]
fn state_store_watermark_survives_reload_and_is_keyed() {
    let dir = std::env::temp_dir().join(format!(
        "uwuwu-mcp-surface-{}-{}",
        std::process::id(),
        "reload"
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.json");
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    {
        let store = crate::state::StateStore::load(path.clone(), clock.clone());
        store.mcp_surface_set("http://127.0.0.1:9", "/tmp/wd", "36:abc");
    }
    let reloaded = crate::state::StateStore::load(path, clock);
    assert_eq!(
        reloaded.mcp_surface_get("http://127.0.0.1:9", "/tmp/wd"),
        Some("36:abc".to_string()),
        "watermark секции mcp_surface пережил рестарт"
    );
    assert_eq!(
        reloaded.mcp_surface_get("http://127.0.0.1:9", "/tmp/other"),
        None,
        "другая директория — не матчится"
    );
    assert_eq!(
        reloaded.mcp_surface_get("http://127.0.0.1:10", "/tmp/wd"),
        None,
        "другой serve base — не матчится"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

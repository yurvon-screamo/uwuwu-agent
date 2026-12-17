//! Пины холодного 404 и реестра мёртвых локаций (#2684): таблица
//! подтверждающего GET, доказательство базы из watermark, запрет
//! записи префлайтом, снятие отметки переходами, персист реестра.

use super::super::OpencodeClient;
use super::surface_hash;
use super::tests::{client, stub, FakeStore, CONNECTED};
use super::transition::{classify_confirm_get, ConfirmGet};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uwuwu_usecase::{McpSurfaceOutcome, McpSurfaceStore, UsecaseError};

const NEEDS_AUTH: &str = r#"{"data":[{"name":"uwuwu","status":{"status":"needs_auth"}}]}"#;
const EMPTY: &str = r#"{"location":{"directory":"/tmp/wd"},"data":[]}"#;
fn c404() -> (&'static str, String) {
    ("HTTP/1.1 404 Not Found", "{}".into())
}
fn c204() -> (&'static str, String) {
    ("HTTP/1.1 204 No Content", String::new())
}

fn fake() -> Arc<FakeStore> {
    Arc::new(FakeStore {
        map: Mutex::new(HashMap::new()),
    })
}

fn proven(store: &FakeStore, base: &str) {
    store.mcp_surface_set(base, "/tmp/proven", "1:seed");
}

#[test]
fn confirm_get_classification_table_is_complete() {
    let code = |c: u16| reqwest::StatusCode::from_u16(c).unwrap();
    let v = |s: &str| serde_json::from_str(s).expect("json");
    assert_eq!(classify_confirm_get(code(404), &v("{}")), ConfirmGet::Dead);
    assert_eq!(
        classify_confirm_get(code(200), &v(CONNECTED)),
        ConfirmGet::Exists
    );
    assert_eq!(
        classify_confirm_get(code(200), &v(NEEDS_AUTH)),
        ConfirmGet::Exists,
        "запись любого статуса доказывает существование"
    );
    for body in [
        EMPTY,
        r#"{"data":[{"name":"uwuwu","status":{"status":"pending"}}]}"#,
    ] {
        assert_eq!(
            classify_confirm_get(code(200), &v(body)),
            ConfirmGet::Ambiguous,
            "2xx без терминальной записи — неоднозначно: {body}"
        );
    }
    for c in [302u16, 400, 401, 403, 500] {
        assert_eq!(
            classify_confirm_get(code(c), &v(CONNECTED)),
            ConfirmGet::Ambiguous,
            "HTTP {c} на подтверждающем GET — строка-остаток"
        );
    }
}

#[tokio::test]
async fn cold_404_then_get_entry_connects_second_time_and_transitions() {
    let (base, _hits) = stub(vec![
        c404(),
        ("HTTP/1.1 200 OK", NEEDS_AUTH.into()),
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = fake();
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("cold"),
        McpSurfaceOutcome::Transitioned
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/wd"),
        Some(surface_hash())
    );
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

#[tokio::test]
async fn dead_get404_marks_and_returns_skipped_dead_when_base_proven() {
    let (base, _hits) = stub(vec![c404(), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("dead"),
        McpSurfaceOutcome::SkippedDead,
        "первый контакт — SkippedDead, не Err (Low-1 ревью №6)"
    );
    assert!(store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

#[tokio::test]
async fn dead_get404_never_marks_unproven_base() {
    let (base, hits) = stub(vec![c404(), c404()]);
    let store = fake();
    let client = client(base.clone(), store.clone());
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert_eq!(
        hits.lock().unwrap().len(),
        2,
        "connect + подтверждающий GET"
    );
}

#[tokio::test]
async fn marked_location_skips_with_zero_http() {
    let (base, hits) = stub(vec![]);
    let store = fake();
    proven(&store, &base);
    store.mcp_surface_dead_mark(&base, "/tmp/wd");
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("skip"),
        McpSurfaceOutcome::SkippedDead
    );
    assert!(
        hits.lock().unwrap().is_empty(),
        "пропуск по реестру — ноль HTTP"
    );
}

#[tokio::test]
async fn entry_then_second_connect_404_is_loud_and_never_marks() {
    let (base, _hits) = stub(vec![c404(), ("HTTP/1.1 200 OK", NEEDS_AUTH.into()), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone());
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

#[tokio::test]
async fn ambiguous_empty_get_polls_until_entry_within_five_seconds() {
    // Решение владельца 17.12.2026: потолок добора 5 с, поллинг GET
    // каждые 500 мс; запись появляется внутри окна — переход следом.
    let (base, _hits) = stub(vec![
        c404(),
        ("HTTP/1.1 200 OK", EMPTY.into()),
        ("HTTP/1.1 200 OK", EMPTY.into()),
        ("HTTP/1.1 200 OK", NEEDS_AUTH.into()),
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = fake();
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("poll"),
        McpSurfaceOutcome::Transitioned
    );
}

#[tokio::test]
async fn ambiguous_still_empty_after_five_seconds_is_loud_without_mark() {
    let mut responses = vec![c404()];
    for _ in 0..12 {
        responses.push(("HTTP/1.1 200 OK", EMPTY.into()));
    }
    let (base, _hits) = stub(responses);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone());
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert_eq!(store.mcp_surface_get(&base, "/tmp/wd"), None);
}

#[tokio::test]
async fn preflight_get404_never_marks_and_is_loud_session() {
    let (base, _hits) = stub(vec![("HTTP/1.1 200 OK", CONNECTED.into()), c404(), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone());
    let err = client.mcp_preflight_op("/tmp/wd").await.unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(
        !store.mcp_surface_dead_marked(&base, "/tmp/wd"),
        "запрет записи: префлайт отметку не пишет"
    );
}

#[tokio::test]
async fn preflight_on_marked_existing_transitions_and_clears_mark() {
    let (base, _hits) = stub(vec![
        ("HTTP/1.1 200 OK", CONNECTED.into()),
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = fake();
    store.mcp_surface_dead_mark(&base, "/tmp/wd");
    let client = client(base.clone(), store.clone());
    client
        .mcp_preflight_op("/tmp/wd")
        .await
        .expect("префлайт помеченной существующей лечится переходом");
    assert!(
        !store.mcp_surface_dead_marked(&base, "/tmp/wd"),
        "успешный переход снимает отметку"
    );
    assert_eq!(
        store.mcp_surface_get(&base, "/tmp/wd"),
        Some(surface_hash())
    );
}

#[tokio::test]
async fn fresh_outcome_clears_dead_mark_without_http() {
    let (base, hits) = stub(vec![]);
    let store = fake();
    store.mcp_surface_set(&base, "/tmp/wd", &surface_hash());
    store.mcp_surface_dead_mark(&base, "/tmp/wd");
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("fresh"),
        McpSurfaceOutcome::Fresh
    );
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert!(hits.lock().unwrap().is_empty());
}

/// Живой срез 4 (#2684): реальный клиент против throwaway serve
/// версии исполнителя. Запуск:
/// `UWUWU_LIVE_SERVE_BASE=http://127.0.0.1:18991
///  UWUWU_LIVE_SERVE_PASSWORD=… cargo test -p uwuwu-server \
///   live_throwaway -- --ignored --nocapture`
/// Cold: запись есть (needs_auth без прод-авторизации на стенде) →
/// connect №2 → поллинг терминален — hold, отметки нет. Dead:
/// GET 404 при доказанной базе → SkippedDead + отметка.
#[tokio::test]
#[ignore = "live throwaway serve via UWUWU_LIVE_SERVE_BASE/PASSWORD"]
async fn live_throwaway_cold_and_dead_through_real_client() {
    let base = std::env::var("UWUWU_LIVE_SERVE_BASE").expect("UWUWU_LIVE_SERVE_BASE");
    let password = std::env::var("UWUWU_LIVE_SERVE_PASSWORD").expect("password env");
    let store = fake();
    proven(&store, &base);
    let client =
        OpencodeClient::new(base.clone(), password, None).with_surface_store(store.clone());
    let cold = std::env::temp_dir().join(format!("uwuwu-live-cold-{}", std::process::id()));
    std::fs::create_dir_all(&cold).expect("cold dir");
    let err = client
        .mcp_surface_ensure(cold.to_str().expect("utf8"), true)
        .await
        .expect_err("cold без прод-авторизации стенда — терминальный поллинг");
    assert!(err.is_mcp_preflight(), "cold hold, факт: {err}");
    assert!(
        !store.mcp_surface_dead_marked(&base, cold.to_str().expect("utf8")),
        "существующая локация в реестр не попадает"
    );
    let dead = "/tmp/opencode/2684/no-such-dir-live-2684";
    assert_eq!(
        client.mcp_surface_ensure(dead, true).await.expect("dead"),
        McpSurfaceOutcome::SkippedDead
    );
    assert!(store.mcp_surface_dead_marked(&base, dead));
}

/// Персист реестра: Json-reload переживает отметку и доказательство
/// базы; PG-секции несут секцию `mcp_surface_dead`, и круг
/// `from_sections` → `sections_snapshot` её не теряет.
#[test]
fn dead_registry_survives_json_reload_and_pg_section_roundtrip() {
    let dir = std::env::temp_dir().join(format!("uwuwu-mcp-dead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.json");
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    let (base, dir_wd) = ("http://127.0.0.1:9", "/tmp/wd");
    {
        let store = crate::state::StateStore::load(path.clone(), clock.clone());
        store.mcp_surface_set(base, "/tmp/proven", "1:seed");
        store.mcp_surface_dead_mark(base, dir_wd);
        store.mcp_surface_flush_dead();
    }
    let reloaded = crate::state::StateStore::load(path, clock);
    assert!(
        reloaded.mcp_surface_dead_marked(base, dir_wd),
        "Json-reload"
    );
    assert!(
        reloaded.mcp_surface_dead_proven(base),
        "доказательство базы"
    );
    assert!(
        !reloaded.mcp_surface_dead_proven("http://127.0.0.1:99"),
        "чужая база префиксом с разделителем не накрывается"
    );
    let snap = reloaded
        .state
        .lock()
        .expect("state lock")
        .sections_snapshot()
        .expect("snapshot");
    let key = format!("{base}\t{dir_wd}");
    assert!(
        snap.iter()
            .any(|(sec, rows)| sec == "mcp_surface_dead" && rows.iter().any(|(k, _)| k == &key)),
        "секция реестра в PG-снимке: {snap:?}"
    );
    let restored = crate::state::StateFile::from_sections(&snap);
    let snap2 = restored.sections_snapshot().expect("snapshot2");
    assert!(
        snap2
            .iter()
            .any(|(sec, rows)| sec == "mcp_surface_dead" && rows.iter().any(|(k, _)| k == &key)),
        "круг from_sections пережил секцию реестра"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

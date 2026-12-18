//! Пины тестировщика #2684: связка перехода, доказательства базы,
//! добора и персиста реестра мёртвых (сверх пинов разработчика).

use super::*;
use std::sync::Arc;
use uwuwu_usecase::McpSurfaceStore;

fn state_store(
    path: std::path::PathBuf,
    clock: Arc<dyn uwuwu_usecase::Clock>,
) -> Arc<dyn McpSurfaceStore> {
    Arc::new(crate::state::StateStore::load(path, clock))
}

/// Главный путь: первый контакт мёртвой локации помечает её и пишет
/// на диск, reload переживает отметку, второй boot пропускает её без
/// HTTP. Мутации: снять проверку реестра, выкинуть flush или проводку
/// секции — красные.
#[tokio::test]
async fn persisted_dead_mark_skips_next_boot_without_http() {
    // Arrange: доказанная база и живые 404 connect + подтверждающего GET.
    let dir = std::env::temp_dir().join(format!("uwuwu-tester-dead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.json");
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    let (base, _hits) = stub(vec![c404(), c404()]);
    let store = state_store(path.clone(), clock.clone());
    store.mcp_surface_set(&base, "/tmp/proven", "1:seed");
    let client =
        OpencodeClient::new(base.clone(), "pw".into(), None).with_surface_store(store.clone());

    // Act: первый boot — первый контакт мёртвой локации.
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/dead", true)
            .await
            .expect("first boot"),
        McpSurfaceOutcome::SkippedDead
    );
    store.mcp_surface_flush_dead();
    drop(client);

    // Assert: reload видит отметку; второй boot не посылает HTTP (стаб
    // первого прохода уже мёртв — запрос дал бы транспортную ошибку).
    let reloaded = state_store(path.clone(), clock);
    assert!(
        reloaded.mcp_surface_dead_marked(&base, "/tmp/dead"),
        "отметка пережила reload JSON-стора"
    );
    let client2 = OpencodeClient::new(base.clone(), "pw".into(), None).with_surface_store(reloaded);
    assert_eq!(
        client2
            .mcp_surface_ensure("/tmp/dead", true)
            .await
            .expect("second boot"),
        McpSurfaceOutcome::SkippedDead,
        "второй boot пропускает мёртвую без HTTP"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Переход, записавший watermark в этом же проходе, доказывает базу:
/// следующая мёртвая локация помечается, а не остаётся громким Err.
#[tokio::test]
async fn transition_proves_base_and_next_dead_marks_in_same_pass() {
    let (base, hits) = stub(vec![
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
        c404(),
        c404(),
    ]);
    let store = fake();
    let client = client(base.clone(), store.clone());
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("existing transitions"),
        McpSurfaceOutcome::Transitioned
    );
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/dead", true)
            .await
            .expect("dead after proof"),
        McpSurfaceOutcome::SkippedDead
    );
    assert!(store.mcp_surface_dead_marked(&base, "/tmp/dead"));
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            POST_CONNECT,
            GET_MCP,
            "POST /api/experimental/mcp/uwuwu/connect?location%5Bdirectory%5D=/tmp/dead HTTP/1.1",
            "GET /api/mcp?location%5Bdirectory%5D=/tmp/dead HTTP/1.1",
        ]
    );
}

/// Транспортный отказ подтверждающего GET — строка «неоднозначно»:
/// добор продолжает поллинг и доходит до записи существующей локации.
#[tokio::test]
async fn transport_failure_on_confirm_get_polls_to_existing_entry() {
    let (base, hits) = stub(vec![
        c404(),
        ("DROP", "{}".into()),
        ("HTTP/1.1 200 OK", NEEDS_AUTH.into()),
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = fake();
    let client = client(base.clone(), store.clone()).with_confirm_dobor(500, 50);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("poll after transport"),
        McpSurfaceOutcome::Transitioned
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [POST_CONNECT, GET_MCP, GET_MCP, POST_CONNECT, GET_MCP],
        "транспортный отказ GET не прекращает добор"
    );
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
}

/// Добор может выйти на 404 подтверждающего GET: локация помечается
/// мёртвой по доказанной базе, а не остаётся громким Session.
#[tokio::test]
async fn ambiguous_poll_concluding_get404_marks_dead() {
    let (base, hits) = stub(vec![c404(), ("HTTP/1.1 200 OK", EMPTY.into()), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone()).with_confirm_dobor(500, 50);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("dobor to dead"),
        McpSurfaceOutcome::SkippedDead
    );
    assert!(store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [POST_CONNECT, GET_MCP, GET_MCP],
        "пустая форма → повтор GET → 404 → реестр"
    );
}

/// Ленивый персист: отметка не пишет файл до flush_dead, а flush
/// персистит её одним сохранением (переживает reload).
#[test]
fn dead_mark_stays_in_memory_until_flush() {
    let dir = std::env::temp_dir().join(format!("uwuwu-tester-lazy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.json");
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    let store = state_store(path.clone(), clock.clone());
    let base = "http://127.0.0.1:9";
    store.mcp_surface_set(base, "/tmp/proven", "1:seed");
    store.mcp_surface_dead_mark(base, "/tmp/dead");
    let before = std::fs::read_to_string(&path).expect("state file after watermark");
    assert!(
        !before.contains("/tmp/dead"),
        "отметка не персистится до flush: {before}"
    );
    store.mcp_surface_flush_dead();
    let reloaded = state_store(path, clock);
    assert!(
        reloaded.mcp_surface_dead_marked(base, "/tmp/dead"),
        "flush_dead персистит отметку"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

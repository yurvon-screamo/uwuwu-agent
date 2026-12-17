//! Пины холодного 404 и реестра мёртвых локаций (#2684): таблица
//! подтверждающего GET, доказательство базы из watermark, запрет
//! записи префлайтом, снятие отметки переходами, персист реестра.

use super::super::OpencodeClient;
use super::surface_hash;
use super::tests::{client, stub, stub_delayed, FakeStore, CONNECTED};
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

const POST_CONNECT: &str =
    "POST /api/experimental/mcp/uwuwu/connect?location%5Bdirectory%5D=/tmp/wd HTTP/1.1";
const GET_MCP: &str = "GET /api/mcp?location%5Bdirectory%5D=/tmp/wd HTTP/1.1";

/// Прод-дефолт добора — решением владельца 5 с / 500 мс; пины потолка
/// задают поля SurfaceCtx явно, чтобы не спать полный бюджет.
#[test]
fn confirm_dobor_defaults_match_owner_decision() {
    let c = OpencodeClient::new("http://127.0.0.1:1".into(), "pw".into(), None)
        .with_surface_store(fake());
    let ctx = c
        .surface_ctx
        .expect("контекст поверхности после with_surface_store");
    assert_eq!(
        (ctx.confirm_budget_ms, ctx.confirm_poll_ms),
        (5_000, 500),
        "потолок добора из дословного решения владельца 17.12.2026"
    );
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
    let (base, hits) = stub(vec![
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
        hits.lock().unwrap().as_slice(),
        [POST_CONNECT, GET_MCP, POST_CONNECT, GET_MCP],
        "цепочка 404 → GET → повторный connect → опрос connected"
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
        "первый контакт — SkippedDead, не Err (#2684)"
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
        hits.lock().unwrap().as_slice(),
        [POST_CONNECT, GET_MCP],
        "connect + подтверждающий GET, повторов нет"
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
    let (base, hits) = stub(vec![c404(), ("HTTP/1.1 200 OK", NEEDS_AUTH.into()), c404()]);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone());
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [POST_CONNECT, GET_MCP, POST_CONNECT],
        "второй connect реально выполнен и его 404 — громкий Session"
    );
}

#[tokio::test]
async fn ambiguous_empty_get_polls_until_entry_within_five_seconds() {
    // Решение владельца 17.12.2026: потолок добора 5 с, поллинг GET
    // каждые 500 мс; запись появляется внутри окна — переход следом.
    // Тест укорачивает интервал полями SurfaceCtx — поведение то же.
    let (base, hits) = stub(vec![
        c404(),
        ("HTTP/1.1 200 OK", EMPTY.into()),
        ("HTTP/1.1 200 OK", EMPTY.into()),
        ("HTTP/1.1 200 OK", NEEDS_AUTH.into()),
        c204(),
        ("HTTP/1.1 200 OK", CONNECTED.into()),
    ]);
    let store = fake();
    let client = client(base.clone(), store.clone()).with_confirm_dobor(5_000, 50);
    assert_eq!(
        client
            .mcp_surface_ensure("/tmp/wd", true)
            .await
            .expect("poll"),
        McpSurfaceOutcome::Transitioned
    );
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [
            POST_CONNECT,
            GET_MCP,
            GET_MCP,
            GET_MCP,
            POST_CONNECT,
            GET_MCP
        ],
        "добор поллит GET до записи, затем повторный connect и опрос"
    );
}

#[tokio::test]
async fn ambiguous_still_empty_after_budget_is_loud_without_mark() {
    // Потолок пинится числом GET и временем: начальный + budget/poll
    // повторов и не меньше бюджета по elapsed (нижняя граница держит
    // интервал: сон убран — elapsed около нуля, тест краснеет).
    // Бюджет 400/100 — ровно 4 повтора и ≥400 мс сна (#2684).
    let mut responses = vec![c404()];
    for _ in 0..7 {
        responses.push(("HTTP/1.1 200 OK", EMPTY.into()));
    }
    let (base, hits) = stub(responses);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone()).with_confirm_dobor(400, 100);
    let started = std::time::Instant::now();
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(400),
        "добор длится не меньше бюджета: факт {:?}",
        started.elapsed()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(2_000),
        "укороченный бюджет не спит полный прод-потолок"
    );
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(
        err.to_string().contains("verdict Ambiguous"),
        "текст ошибки несёт фактический вердикт, факт: {err}"
    );
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    assert_eq!(store.mcp_surface_get(&base, "/tmp/wd"), None);
    let hits = hits.lock().unwrap();
    assert_eq!(
        hits.iter().filter(|h| h.starts_with("GET ")).count(),
        5,
        "начальный GET + 4 повтора потолка: {hits:?}"
    );
    assert_eq!(hits.first().map(String::as_str), Some(POST_CONNECT));
}

/// Страж границы добора по времени (#2684): медленный GET (200 мс на
/// ответ) при бюджете 400/100. Верный код: начальный GET к ~200 мс,
/// сон 100 мс, второй GET к ~500 мс — elapsed за потолком, стоп:
/// 2 GET. Без условия по elapsed счётчик даёт все 5 GET за ~1.4 с.
#[tokio::test]
async fn ambiguous_slow_get_does_not_stretch_ceiling() {
    let mut responses = vec![c404()];
    for _ in 0..6 {
        responses.push(("HTTP/1.1 200 OK", EMPTY.into()));
    }
    let (base, hits) = stub_delayed(responses, 200);
    let store = fake();
    proven(&store, &base);
    let client = client(base.clone(), store.clone()).with_confirm_dobor(400, 100);
    let started = std::time::Instant::now();
    let err = client
        .mcp_surface_ensure("/tmp/wd", true)
        .await
        .unwrap_err();
    assert!(matches!(err, UsecaseError::Session(_)), "факт: {err}");
    assert!(!store.mcp_surface_dead_marked(&base, "/tmp/wd"));
    let hits = hits.lock().unwrap();
    let gets = hits.iter().filter(|h| h.starts_with("GET ")).count();
    assert!(
        gets < 3,
        "медленный GET не растягивает окно за бюджет: {gets} GET за {:?}",
        started.elapsed()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1_200),
        "без условия по elapsed было бы ~1.4 с и 5 GET: факт {:?}",
        started.elapsed()
    );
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
    let (base, hits) = stub(vec![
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
    assert_eq!(
        hits.lock().unwrap().as_slice(),
        [GET_MCP, POST_CONNECT, GET_MCP],
        "проба префлайта реестр не читает — переход выполнен по HTTP"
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
/// Предусловие стенда: запись `uwuwu` доходит до `connected` или
/// терминального статуса в окне добора; медленный/зависший MCP даёт
/// остаток добора — громкий Session, который тест принимает, но
/// сценарий перехода при нём не проверен.
/// Как читать результат: переход проверен только при
/// `cold location outcome: Ok(Transitioned)`; `Err(McpPreflight)` и
/// `Err(Session(… confirm GET verdict Ambiguous …))` допустимы, но
/// переход при них не проверен. `UWUWU_LIVE_EXPECT=transitioned|hold`
/// сужает допустимый исход под стенд: на connected-стенде с
/// `transitioned` остаток добора снова красный.
/// Cold: запись есть → connect №2 → либо переход с watermark
/// (`connected` на стенде), либо терминальный поллинг — hold без
/// watermark, либо остаток добора — Session без watermark; отметки нет
/// во всех исходах. Dead: GET 404 при доказанной базе → SkippedDead +
/// отметка.
#[tokio::test]
#[ignore = "live throwaway serve via UWUWU_LIVE_SERVE_BASE/PASSWORD"]
async fn live_throwaway_cold_and_dead_through_real_client() {
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let base = std::env::var("UWUWU_LIVE_SERVE_BASE").expect("UWUWU_LIVE_SERVE_BASE");
    let password = std::env::var("UWUWU_LIVE_SERVE_PASSWORD").expect("password env");
    let expected = std::env::var("UWUWU_LIVE_EXPECT").ok();
    if let Some(value) = expected.as_deref() {
        assert!(
            matches!(value, "transitioned" | "hold"),
            "UWUWU_LIVE_EXPECT: transitioned|hold, факт: {value}"
        );
    }
    let store = fake();
    proven(&store, &base);
    let client =
        OpencodeClient::new(base.clone(), password, None).with_surface_store(store.clone());
    let cold = std::env::temp_dir().join(format!("uwuwu-live-cold-{}", std::process::id()));
    let _cold_guard = DirGuard(cold.clone());
    std::fs::create_dir_all(&cold).expect("cold dir");
    let cold_path = cold.to_str().expect("utf8");
    let cold_outcome = client.mcp_surface_ensure(cold_path, true).await;
    println!("cold location outcome: {cold_outcome:?}");
    match cold_outcome {
        Ok(outcome) => {
            assert_ne!(
                expected.as_deref(),
                Some("hold"),
                "стенд ожидался в hold, а получен переход"
            );
            assert_eq!(
                outcome,
                McpSurfaceOutcome::Transitioned,
                "существующая холодная без терминального статуса стенда переходит"
            );
            assert_eq!(
                store.mcp_surface_get(&base, cold_path),
                Some(surface_hash()),
                "переход существующей доказан watermark"
            );
        }
        Err(err) => {
            match expected.as_deref() {
                Some("transitioned") => panic!("ожидался переход Ok(Transitioned), факт: {err}"),
                Some("hold") => assert!(
                    err.is_mcp_preflight(),
                    "ожидался терминальный hold, факт: {err}"
                ),
                _ => {
                    let ambiguous = matches!(
                        &err,
                        UsecaseError::Session(msg) if msg.contains("confirm GET verdict Ambiguous")
                    );
                    assert!(
                        err.is_mcp_preflight() || ambiguous,
                        "терминальный статус или остаток добора — ожидаемый исход, факт: {err}"
                    );
                }
            }
            assert_eq!(
                store.mcp_surface_get(&base, cold_path),
                None,
                "hold или остаток добора без перехода не пишет watermark"
            );
        }
    }
    assert!(
        !store.mcp_surface_dead_marked(&base, cold_path),
        "существующая локация в реестр не попадает"
    );
    let dead = std::env::temp_dir().join(format!("uwuwu-live-dead-absent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dead);
    let dead = dead.to_str().expect("utf8");
    let dead_outcome = client.mcp_surface_ensure(dead, true).await;
    println!("dead location outcome: {dead_outcome:?}");
    assert_eq!(dead_outcome.expect("dead"), McpSurfaceOutcome::SkippedDead);
    assert!(store.mcp_surface_dead_marked(&base, dead));
}

/// Разделитель доказательства базы упражняется обратным порядком
/// через настоящий StateStore: доказана длинная база, короткая
/// префиксная не накрывается (#2684, ревью результата Common-3).
#[test]
fn dead_proven_prefix_requires_tab_separator_through_state_store() {
    let dir = std::env::temp_dir().join(format!("uwuwu-mcp-dead-sep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    let store = crate::state::StateStore::load(dir.join("state.json"), clock);
    store.mcp_surface_set("http://127.0.0.1:99", "/tmp/x", "1:seed");
    assert!(store.mcp_surface_dead_proven("http://127.0.0.1:99"));
    assert!(
        !store.mcp_surface_dead_proven("http://127.0.0.1:9"),
        "без табуляции префикс чужой базы накрыл бы чужое доказательство"
    );
    let _ = std::fs::remove_dir_all(&dir);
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

#[path = "mcp_surface_tester_tests.rs"]
mod tester_tests;

#[path = "mcp_surface_tester_seam_tests.rs"]
mod tester_seam_tests;

//! Стойкость клиентского стора (#1814): рестарт не теряет регистрации.

use super::support::{test_dir, FakeClock};
use oauth_as::{store::Storage, Client, ClientAuth, GrantType, ScopeSet};

fn client(id: &str) -> Client {
    Client {
        client_id: oauth_as::ClientId::new(id),
        auth: ClientAuth::Public,
        grant_types: vec![GrantType::AuthorizationCode],
        redirect_uris: vec!["http://127.0.0.1:8099/cb".to_string()],
        allowed_scopes: ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
        default_scopes: ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
        name: None,
        registration: None,
    }
}

#[tokio::test]
async fn client_survives_store_restart() {
    let holder = test_dir("store");
    let dir = holder.path();
    let file = dir.join("state.json");
    let clock = std::sync::Arc::new(FakeClock::new(1_700_000_000_000));
    let as_clock = clock.clone() as std::sync::Arc<dyn uwuwu_usecase::Clock>;
    let mk = || {
        super::FileClientStore::new(
            file.with_file_name("oauth-clients.json"),
            vec!["mcp:tools".to_string()],
            30,
            100,
            as_clock.clone(),
        )
        .expect("store new")
    };
    mk().bootstrap().await.expect("bootstrap");
    mk().put_client(client("restart-me")).await.expect("put");
    // Новый инстанс на том же файле — регистрация на месте.
    let reloaded = mk();
    reloaded.bootstrap().await.expect("re-bootstrap");
    let found = reloaded
        .get_client(&oauth_as::ClientId::new("restart-me"))
        .await
        .expect("read")
        .expect("client survived restart");
    assert_eq!(found.client_id.as_str(), "restart-me");
}

#[tokio::test]
async fn corrupt_file_is_loud_not_silent() {
    let holder = test_dir("store-corrupt");
    let dir = holder.path();
    let file = dir.join("oauth-clients.json");
    std::fs::write(&file, "{not json").expect("corrupt fixture");
    let clock = std::sync::Arc::new(FakeClock::new(1_700_000_000_000));
    let store = super::FileClientStore::new(
        file.clone(),
        vec!["mcp:tools".to_string()],
        30,
        100,
        clock.clone() as std::sync::Arc<dyn uwuwu_usecase::Clock>,
    )
    .expect("store new");
    assert!(
        store.bootstrap().await.is_err(),
        "битый файл — громкий отказ"
    );
    // Улика рядом, исходник не затёрт пустым.
    let kept = std::fs::read_dir(dir)
        .expect("ls")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .any(|n| n.starts_with("oauth-clients.json.corrupt-"));
    assert!(kept, "улика corrupt-* на месте");
    for entry in std::fs::read_dir(dir).expect("ls").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("oauth-clients.json.corrupt-") {
            let body = std::fs::read_to_string(entry.path()).unwrap_or_default();
            assert!(body.contains("not json"), "улика хранит исходник");
        }
    }
}

/// Живая порча не трогает файл: карантин — только старт, DCR — громкий
/// 500 без улики, старая регистрация жива в памяти.
#[tokio::test]
async fn live_corrupt_does_not_quarantine() {
    let holder = test_dir("store-live-corrupt");
    let dir = holder.path();
    let file = dir.join("oauth-clients.json");
    let clock = std::sync::Arc::new(FakeClock::new(1_700_000_000_000));
    let as_clock = clock.clone() as std::sync::Arc<dyn uwuwu_usecase::Clock>;
    let store = super::FileClientStore::new(
        file.clone(),
        vec!["mcp:tools".to_string()],
        30,
        100,
        as_clock,
    )
    .expect("store new");
    store.bootstrap().await.expect("чистый старт");
    store.put_client(client("live-old")).await.expect("put");
    // Порча на живом процессе — как ручная правка мимо рестарта.
    std::fs::write(&file, "{not json").expect("corrupt fixture");
    let err = store
        .put_client(client("live-new"))
        .await
        .expect_err("битый стор — громко");
    assert!(
        err.to_string().contains("corrupt"),
        "причина в ошибке: {err}"
    );
    // Файл на месте без улики — следующий старт увидит порчу, а не пустоту.
    assert_eq!(
        std::fs::read_to_string(&file).expect("file stays"),
        "{not json"
    );
    let quarantined = std::fs::read_dir(dir)
        .expect("ls")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .any(|n| n.starts_with("oauth-clients.json.corrupt-"));
    assert!(!quarantined, "живой процесс улику не сохраняет");
    // Старая регистрация жива в памяти.
    let found = store
        .get_client(&oauth_as::ClientId::new("live-old"))
        .await
        .expect("read")
        .expect("жива в памяти");
    assert_eq!(found.client_id.as_str(), "live-old");
}

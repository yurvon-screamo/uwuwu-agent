//! Пины и пробы серверного чтения blob (#1915, ревью-раунд 1).
//! Вынесено из s3.rs: тот же прецедент, что gate_timeout_pin_tests —
//! инлайновый рост file-complexity тронутого файла — Common.

use super::*;

#[test]
fn blob_get_budgets_are_pinned() {
    assert!(
        !BLOB_GET_TIMEOUT.is_zero()
            && BLOB_GET_TIMEOUT < Duration::from_secs(uwuwu_usecase::runtime_values::poll_sec()),
        "бюджет чтения {BLOB_GET_TIMEOUT:?}: ноль или больше тика — \
         висящий вызов глотает конвейер (#1502)"
    );
    assert!(
        !BLOB_GET_SIGN_TTL.is_zero() && BLOB_GET_SIGN_TTL <= Duration::from_secs(600),
        "подпись чтения {BLOB_GET_SIGN_TTL:?} вне коридора"
    );
}

/// Поведенческий пин класса #1502: молчащий эндпоинт отдаёт ошибку
/// ровно по бюджету клиента, а не вешает MCP-вызов. Сторож строже
/// бюджета — на регрессии «клиент без timeout()» сработает первым.
#[tokio::test(start_paused = true)]
async fn hung_endpoint_times_out_at_blob_get_budget() {
    // Клиент ходит на `localhost` (virtual-host bucket.localhost): слушаем
    // dual-stack, иначе на резолвере с localhost → только 127.0.0.1
    // соединение будет отвергнуто до таймаута и пин ложно краснеет.
    let listener = std::net::TcpListener::bind("[::]:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        let Ok((_held, _)) = listener.accept() else {
            return;
        };
        std::thread::park();
    });
    let store = TigrisBlobStore::new(TigrisConfig {
        endpoint: format!("http://localhost:{port}"),
        region: "auto".to_string(),
        bucket: "uwuwu-blobs-it".to_string(),
        access_key: "probe".to_string(),
        secret: "probe".to_string(),
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: 7 * 24 * 60 * 60,
        presign_put_ttl_secs: 5 * 60,
        put_sign_ttl_secs: 60,
        attachment_max_bytes: 100 * 1024 * 1024,
    })
    .expect("config");
    let key = BlobKey::parse("blobs/uwuwu/misc/a1b2c3d4-hang.txt").expect("ключ");

    let started = tokio::time::Instant::now();
    let outcome =
        tokio::time::timeout(BLOB_GET_TIMEOUT + Duration::from_secs(60), store.get(&key)).await;
    assert!(
        outcome.is_ok(),
        "сторож сработал: клиент без бюджета (#1502)"
    );
    assert!(outcome.expect("guard").is_err(), "молчащий эндпоинт — Err");
    let waited = started.elapsed();
    assert!(
        waited >= BLOB_GET_TIMEOUT && waited < BLOB_GET_TIMEOUT + Duration::from_secs(2),
        "таймаут должен сработать на {BLOB_GET_TIMEOUT:?}, пришло {waited:?}"
    );
}

/// Потолок применяется к потоку до полной буферизации: объявленная
/// длина ловится сразу, а при chunked-transfer — по нарастающему чанку.
#[tokio::test]
async fn read_bounded_refuses_declared_and_streamed_oversize() {
    let app = axum::Router::new().route(
        "/{*tail}",
        axum::routing::get(|| async {
            let chunk = vec![b'x'; 2048];
            let stream =
                futures::stream::iter((0..8).map(move |_| Ok::<_, std::io::Error>(chunk.clone())));
            axum::body::Body::from_stream(stream)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    let url = format!("http://127.0.0.1:{port}/blob");

    let streamed = reqwest::get(&url).await.expect("GET chunked");
    let err = read_bounded(streamed, 1024, "blobs/uwuwu/misc/x-stream.txt")
        .await
        .expect_err("поток свыше лимита");
    assert!(
        matches!(err, UsecaseError::BlobTooBig(_)),
        "лимит по чанкам: {err}"
    );

    let declared = reqwest::get(&url).await.expect("GET declared");
    let err = read_bounded(declared, 1, "blobs/uwuwu/misc/x-declared.txt")
        .await
        .expect_err("объявленная длина свыше лимита");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
}

/// Живая проба прод-носителя (#1915, Common-ревью): SigV4 GET на
/// настоящем бакете, а не только на локальном HTTP-фейке. Гвард
/// UWUWU_E2E=1 по культуре репозитория; ключ одноразовый, объект
/// удаляется подписанным DELETE в конце пробы.
#[tokio::test]
async fn live_probe_tigris_get_roundtrip_on_real_bucket() {
    if std::env::var("UWUWU_E2E").as_deref() != Ok("1") {
        return;
    }
    let missing: Vec<&str> = S3_ENV_NAMES
        .iter()
        .copied()
        .filter(|name| std::env::var(name).unwrap_or_default().is_empty())
        .collect();
    assert!(missing.is_empty(), "UWUWU_E2E=1: нет env: {missing:?}");
    let store = TigrisBlobStore::new(TigrisConfig {
        endpoint: std::env::var("UWUWU_S3_ENDPOINT").expect("endpoint"),
        region: std::env::var("UWUWU_S3_REGION").expect("region"),
        bucket: std::env::var("UWUWU_S3_BUCKET").expect("bucket"),
        access_key: std::env::var("UWUWU_S3_ACCESS_KEY").expect("access key"),
        secret: std::env::var("UWUWU_S3_SECRET").expect("secret"),
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: 7 * 24 * 60 * 60,
        presign_put_ttl_secs: 5 * 60,
        put_sign_ttl_secs: 60,
        attachment_max_bytes: 100 * 1024 * 1024,
    })
    .expect("config");
    let key = BlobKey::parse(&format!(
        "blobs/uwuwu/misc/{}-read-probe.txt",
        uuid::Uuid::new_v4()
    ))
    .expect("ключ пробы");
    let text = "## alive\n\nSigV4 GET live probe\n";
    store
        .put(&key, "text/plain", text.as_bytes())
        .await
        .expect("probe put");
    let got = store.get(&key).await.expect("probe get");
    assert_eq!(got, text.as_bytes(), "прод-чтение вернуло залитые байты");

    let delete_url = store
        .bucket
        .delete_object(Some(&store.credentials), key.as_str())
        .sign(BLOB_GET_SIGN_TTL);
    let status = store
        .client
        .delete(delete_url)
        .send()
        .await
        .expect("probe delete")
        .status();
    assert!(status.is_success(), "чистка одноразового объекта: {status}");
}

/// Пин границы чтения адаптера (#2374, Common-2 ревью плана): объект
/// больше текстового капа 20 МиБ отдаётся `get_bounded` с капом
/// вложений и отказывается старым `get`; `head`/`delete` круг замкнут.
#[tokio::test]
async fn tigris_get_bounded_reads_past_textual_cap_and_head_delete_roundtrip() {
    use std::net::ToSocketAddrs;
    if "uwuwu-blobs-it.localhost:1".to_socket_addrs().is_err() {
        eprintln!("*.localhost не резолвится — интеграционный стенд пропущен");
        return;
    }
    let fake = crate::api::test_support::BlobHttpFake::start().await;
    let store = TigrisBlobStore::new(TigrisConfig {
        endpoint: format!("http://localhost:{}", fake.port),
        region: "auto".to_string(),
        bucket: "uwuwu-blobs-it".to_string(),
        access_key: "tid_it".to_string(),
        secret: "tid_it".to_string(),
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: 7 * 24 * 60 * 60,
        presign_put_ttl_secs: 5 * 60,
        put_sign_ttl_secs: 60,
        attachment_max_bytes: 100 * 1024 * 1024,
    })
    .expect("конфиг валиден");
    let key = BlobKey::parse("blobs/uwuwu/misc/a1b2c3d4-big.bin").expect("ключ валиден");
    let big = vec![b'x'; 21 * 1024 * 1024];
    fake.objects.lock().expect("lock").insert(
        key.as_str().to_string(),
        (big.clone(), "application/octet-stream".to_string()),
    );

    let old = store
        .get(&key)
        .await
        .expect_err("старый get упирается в 20 МиБ");
    assert!(matches!(old, UsecaseError::BlobTooBig(_)), "{old}");

    let read = store
        .get_bounded(&key, 100 * 1024 * 1024)
        .await
        .expect("get_bounded с капом вложений читает 21 МиБ");
    assert_eq!(read.len(), big.len());
    let capped = store
        .get_bounded(&key, 1024)
        .await
        .expect_err("сверх переданного капа — отказ");
    assert!(matches!(capped, UsecaseError::BlobTooBig(_)), "{capped}");

    assert_eq!(
        store.head(&key).await.expect("head"),
        Some(big.len() as u64),
        "head отдаёт размер без чтения"
    );
    store.delete(&key).await.expect("delete");
    assert_eq!(store.head(&key).await.expect("head after delete"), None);
}

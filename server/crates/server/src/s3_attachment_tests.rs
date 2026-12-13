//! Пин границы чтения адаптера вложений (#2374, Common-2 ревью плана).

use super::*;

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

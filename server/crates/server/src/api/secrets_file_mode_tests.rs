//! Файловый режим секретов (#2621), хвост покрытия от тестера: описание
//! резерва доходит до записи при confirm (и перезапись — overwritten),
//! транзиентные отказы `put_entry` (путь с описанием) и чтения стадии
//! (`get` после успешного head) резерв возвращают, а не сиротят объект.
//! Отдельный файл: `secrets_tests.rs` у снимка size_limits.

use super::secrets_tests::{call, hub_with_secrets, parse_reserve};
use super::test_support::{blob_limits, BlobHttpFake, HttpBlobStore};
use serde_json::json;
use std::sync::Arc;

/// Агентский шаг как у живого пользователя: байты из файла на диске,
/// `curl` из shell по presigned URL; значение в аргументы не попадает.
/// `spawn_blocking`: тест на current-thread runtime, блокирующий
/// `output()` голодал бы фейк бакета на том же потоке.
async fn agent_put_curl(url: &str, content_type: &str, bytes: &[u8]) {
    let url = url.to_string();
    let content_type = content_type.to_string();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let file = std::env::temp_dir().join(format!(
            "uwuwu-secret-2621-{}-{nanos}.bin",
            std::process::id()
        ));
        std::fs::write(&file, &bytes).expect("temp file");
        let out = std::process::Command::new("curl")
            .args([
                "-sS",
                "--fail",
                "--noproxy",
                "*",
                "--max-time",
                "10",
                "-X",
                "PUT",
                "-H",
                &format!("Content-Type: {content_type}"),
                "--data-binary",
            ])
            .arg(format!("@{}", file.display()))
            .arg(&url)
            .output()
            .expect("curl");
        let _ = std::fs::remove_file(&file);
        assert!(
            out.status.success(),
            "curl PUT: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    })
    .await
    .expect("spawn_blocking");
}

/// #2621: описание резерва применяется на confirm, а перезапись
/// существующего ключа файловым путём честно помечена overwritten.
#[tokio::test]
async fn secret_file_mode_description_lands_and_overwrite_receipt() {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(uwuwu_usecase::MemSecretStore::default()),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(Arc::new(HttpBlobStore { fake }), blob_limits());
    let tools = hub_with_secrets(secrets.clone());
    call(&tools, "secret_put", json!({ "project": "origa", "key": "api_token", "value": "старое", "description": "старая мета" })).await.expect("inline put");
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "description": "новая мета" }),
    )
    .await
    .expect("reserve");
    let (id, url, ct) = parse_reserve(&receipt);
    let value = "новое-файловое-значение-2621\n";
    agent_put_curl(&url, &ct, value.as_bytes()).await;
    let done = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("confirm");
    assert_eq!(
        done,
        format!(
            "secret overwritten: secret:origa:api_token ({} bytes)",
            value.len()
        )
    );
    assert!(!done.contains(value));
    assert!(
        objects.lock().expect("lock").is_empty(),
        "временный объект удалён"
    );
    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("get");
    assert_eq!(got, value);
    let entries = secrets.list_entries("origa").await.expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].description.as_deref(),
        Some("новая мета"),
        "мета резерва дошла до записи"
    );
}

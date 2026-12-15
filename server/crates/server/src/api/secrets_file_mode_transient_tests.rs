//! Транзиентный put_entry файлового режима (#2621): тестовая часть,
//! вынесена из secrets_file_mode_tests по канону 200 строк.

use super::secrets_tests::{agent_put, call, hub_with_secrets, parse_reserve};
use super::test_support::{blob_limits, BlobHttpFake, HttpBlobStore};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Первый `put_entry` падает, дальше делегирует памяти (#2621 путь с описанием).
struct FlakyPutEntryStore {
    inner: uwuwu_usecase::MemSecretStore,
    fail_first: AtomicBool,
}

#[async_trait::async_trait]
impl uwuwu_usecase::SecretStore for FlakyPutEntryStore {
    async fn put(
        &self,
        p: &str,
        k: &uwuwu_domain::SecretKey,
        v: &uwuwu_domain::SecretValue,
    ) -> uwuwu_usecase::UsecaseResult<bool> {
        self.inner.put(p, k, v).await
    }
    async fn get(
        &self,
        p: &str,
        k: &uwuwu_domain::SecretKey,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_domain::SecretValue>> {
        self.inner.get(p, k).await
    }
    async fn delete(
        &self,
        p: &str,
        k: &uwuwu_domain::SecretKey,
    ) -> uwuwu_usecase::UsecaseResult<bool> {
        self.inner.delete(p, k).await
    }
    async fn list_keys(
        &self,
        p: &str,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretKey>> {
        self.inner.list_keys(p).await
    }
    async fn list_entries(
        &self,
        p: &str,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretEntry>> {
        self.inner.list_entries(p).await
    }
    async fn put_entry(
        &self,
        p: &str,
        k: &uwuwu_domain::SecretKey,
        v: Option<&uwuwu_domain::SecretValue>,
        d: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<(bool, Option<String>)> {
        if self.fail_first.swap(false, Ordering::SeqCst) {
            return Err(uwuwu_usecase::UsecaseError::SecretIo(
                "transient put_entry failure".into(),
            ));
        }
        self.inner.put_entry(p, k, v, d).await
    }
    async fn values_snapshot(
        &self,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretValue>> {
        self.inner.values_snapshot().await
    }
}

/// #2621: транзиентный отказ `put_entry` после claim (путь с описанием)
/// возвращает резерв — повторный confirm проходит, мета на месте.
#[tokio::test]
async fn secret_file_mode_transient_put_entry_returns_reservation() {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(FlakyPutEntryStore {
            inner: uwuwu_usecase::MemSecretStore::default(),
            fail_first: AtomicBool::new(true),
        }),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(Arc::new(HttpBlobStore { fake }), blob_limits());
    let tools = hub_with_secrets(secrets.clone());
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "description": "стенд" }),
    )
    .await
    .expect("reserve");
    let (id, url, ct) = parse_reserve(&receipt);
    let value = "put-entry-секрет-2621";
    agent_put(&url, &ct, value.as_bytes()).await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("транзиент обязан отказать");
    assert!(err.contains("transient put_entry failure"), "{err}");
    assert!(!err.contains(value), "{err}");
    assert_eq!(
        objects.lock().expect("lock").len(),
        1,
        "staged жив под повторный confirm"
    );
    let done = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("повторный confirm");
    assert!(
        done.contains("secret created: secret:origa:api_token"),
        "{done}"
    );
    assert!(
        objects.lock().expect("lock").is_empty(),
        "staged удалён после успеха"
    );
    let entries = secrets.list_entries("origa").await.expect("entries");
    assert_eq!(entries[0].description.as_deref(), Some("стенд"));
}

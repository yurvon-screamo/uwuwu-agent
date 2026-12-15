//! Транзиентный get стадии файлового режима (#2621): тестовая часть,
//! вынесена из secrets_file_mode_tests по канону 200 строк.

use super::secrets_tests::{agent_put, call, hub_with_secrets, parse_reserve};
use super::test_support::{blob_limits, BlobHttpFake, HttpBlobStore};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Первое чтение стадии (`get` после успешного head) падает, дальше делегирует.
struct FlakyGetStore {
    inner: HttpBlobStore,
    fail_first: AtomicBool,
}

#[async_trait::async_trait]
impl uwuwu_usecase::BlobStore for FlakyGetStore {
    async fn put(
        &self,
        k: &uwuwu_domain::BlobKey,
        ct: &str,
        b: &[u8],
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.put(k, ct, b).await
    }
    async fn get(&self, k: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Vec<u8>> {
        if self.fail_first.swap(false, Ordering::SeqCst) {
            return Err(uwuwu_usecase::UsecaseError::Blob(
                "transient get failure".into(),
            ));
        }
        self.inner.get(k).await
    }
    async fn head(&self, k: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Option<u64>> {
        self.inner.head(k).await
    }
    async fn delete(&self, k: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.delete(k).await
    }
    fn presign_get_url(&self, k: &uwuwu_domain::BlobKey) -> String {
        self.inner.presign_get_url(k)
    }
    fn presign_put_url(&self, k: &uwuwu_domain::BlobKey, ct: &str) -> String {
        self.inner.presign_put_url(k, ct)
    }
}

/// #2621: транзиентный отказ чтения стадии после claim возвращает
/// резерв — повторный confirm проходит тем же id.
#[tokio::test]
async fn secret_file_mode_transient_get_returns_reservation() {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let store = Arc::new(FlakyGetStore {
        inner: HttpBlobStore { fake },
        fail_first: AtomicBool::new(true),
    });
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(uwuwu_usecase::MemSecretStore::default()),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(store, blob_limits());
    let tools = hub_with_secrets(secrets);
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve");
    let (id, url, ct) = parse_reserve(&receipt);
    let value = "get-секрет-2621";
    agent_put(&url, &ct, value.as_bytes()).await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("транзиент обязан отказать");
    assert!(err.contains("transient get failure"), "{err}");
    assert_eq!(
        objects.lock().expect("lock").len(),
        1,
        "staged жив под повторный confirm"
    );
    let not_yet = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("первая попытка ничего не записала");
    assert!(not_yet.contains("не найден"), "{not_yet}");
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
    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("get");
    assert_eq!(got, value);
}

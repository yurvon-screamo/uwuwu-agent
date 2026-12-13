//! Вторая половина юнит-матрицы вложений (#2374): привязка и публичный
//! URL. Фейки носителей — общие с attachments_tests (один источник).

use crate::attachments::attachments_tests::{case, limits, FakeRepo, FakeStore};
use crate::AttachmentUseCase;
use std::sync::Arc;
use uwuwu_domain::AttachmentId;

#[tokio::test]
async fn link_binds_free_only_and_relink_is_refused() {
    let (uc, _store) = case();
    let a = uc
        .place("a.png", b"a", "uwuwu", None, "owner")
        .await
        .expect("place");
    uc.link(std::slice::from_ref(&a.id), 7, Some(42), "uwuwu")
        .await
        .expect("link ok");
    let err = uc
        .link(std::slice::from_ref(&a.id), 8, None, "uwuwu")
        .await
        .expect_err("relink refused");
    assert!(format!("{err}").contains("already linked"), "{err}");
    let err = uc
        .validate_linkable(std::slice::from_ref(&a.id), "other")
        .await
        .expect_err("foreign project refused");
    assert!(format!("{err}").contains("belongs to project"), "{err}");
    let list = uc.list_for_task(7).await.expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].comment_id, Some(42));
}

#[tokio::test]
async fn public_url_without_base_refuses_loudly() {
    let store = Arc::new(FakeStore::default());
    let uc = AttachmentUseCase::ready(
        store,
        Arc::new(FakeRepo::default()),
        limits(),
        String::new(),
    );
    let id = AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b").expect("id");
    let err = uc.public_url(&id).expect_err("no base");
    assert!(format!("{err}").contains("public_base_url"), "{err}");
    assert_eq!(
        AttachmentUseCase::public_path(&id),
        "/attachments/3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b"
    );
}

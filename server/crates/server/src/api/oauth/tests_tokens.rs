//! Токены переживают рестарт стора в redb (#2350): access и refresh
//! лежат рядом с oauth-clients.json, ротация и отзыв семейства
//! работают после пересоздания стора на тех же файлах.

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

/// Токены переживают рестарт стора (#2350): access и refresh лежат в
/// redb рядом с oauth-clients.json, ротация и отзыв семейства работают
/// после пересоздания стора на тех же файлах.
#[tokio::test]
async fn tokens_survive_store_restart() {
    use std::time::{Duration, SystemTime};
    let holder = test_dir("store-tokens");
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
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_000);
    let scopes = ScopeSet::from_tokens(["mcp:tools"]).expect("scope");
    let client_id = oauth_as::ClientId::new("restart-me");
    let mut token = oauth_as::IssuedToken::new(
        "at-1",
        client_id.clone(),
        Some("owner".to_string()),
        scopes.clone(),
        t0,
        t0 + Duration::from_secs(3600),
    );
    token.family_id = Some("fam-1".to_string());
    token.grant_established_at = t0;
    let mut refresh = oauth_as::RefreshTokenRecord::new(
        "rt-1",
        client_id.clone(),
        Some("owner".to_string()),
        scopes,
        "fam-1",
    );
    refresh.grant_established_at = t0;
    let first = mk();
    first.bootstrap().await.expect("bootstrap");
    first
        .put_client(client("restart-me"))
        .await
        .expect("put client");
    assert!(
        matches!(
            first.put_token(token).await.expect("put token"),
            oauth_as::WriteOutcome::Applied
        ),
        "put token applied"
    );
    assert!(
        matches!(
            first.put_refresh_token(refresh).await.expect("put refresh"),
            oauth_as::WriteOutcome::Applied
        ),
        "put refresh applied"
    );
    // Рестарт: старый инстанс отпущен (redb держит файловый лок),
    // новый на тех же файлах.
    drop(first);
    let second = mk();
    second.bootstrap().await.expect("re-bootstrap");
    let got = second
        .get_token("at-1")
        .await
        .expect("get token")
        .expect("token survived restart");
    assert_eq!(got.access_token, "at-1");
    let got_refresh = second
        .get_refresh_token("rt-1")
        .await
        .expect("get refresh")
        .expect("refresh survived restart");
    // Ротация после рестарта: spent + новый access + next.
    let spent = (*got_refresh).clone();
    let mut access2 = oauth_as::IssuedToken::new(
        "at-2",
        client_id.clone(),
        Some("owner".to_string()),
        ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
        t0,
        t0 + Duration::from_secs(3600),
    );
    access2.family_id = Some("fam-1".to_string());
    access2.grant_established_at = t0;
    let mut next = oauth_as::RefreshTokenRecord::new(
        "rt-2",
        client_id.clone(),
        Some("owner".to_string()),
        ScopeSet::from_tokens(["mcp:tools"]).expect("scope"),
        "fam-1",
    );
    next.grant_established_at = t0;
    assert!(
        second
            .rotate_refresh_token(&got_refresh, &spent, &access2, Some(&next))
            .await
            .expect("rotate"),
        "ротация после рестарта"
    );
    // Второй рестарт: ротированные токены на месте, отзыв семейства их сносит.
    drop(second);
    let third = mk();
    third.bootstrap().await.expect("third bootstrap");
    assert!(
        third.get_token("at-2").await.expect("get at-2").is_some(),
        "at-2 пережил второй рестарт"
    );
    assert!(
        third
            .get_refresh_token("rt-2")
            .await
            .expect("get rt-2")
            .is_some(),
        "rt-2 пережил второй рестарт"
    );
    let window = oauth_as::store::RevocationWindow {
        recorded_at: t0,
        until: t0,
    };
    third
        .revoke_token_family("fam-1", window)
        .await
        .expect("revoke");
    assert!(
        third
            .get_token("at-2")
            .await
            .expect("get after revoke")
            .is_none(),
        "отзыв семейства снес access"
    );
    assert!(
        third
            .get_refresh_token("rt-2")
            .await
            .expect("get refresh after revoke")
            .is_none(),
        "отзыв семейства снес refresh"
    );
}

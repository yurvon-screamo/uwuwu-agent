//! Юнит-тесты контракта `[oauth]` (#1814): громкие отказы старта.

use crate::config::{Config, OauthCfg};

fn good() -> OauthCfg {
    OauthCfg {
        issuer: "https://mcp.agent.uwuwu.net".to_string(),
        resource: "https://mcp.agent.uwuwu.net/mcp".to_string(),
        password_env: "TEST_OAUTH_PW".to_string(),
        scopes: vec!["mcp:tools".to_string()],
        register_limit: 10,
        register_window_min: 15,
        login_limit: 10,
        login_window_min: 15,
        client_ttl_days: 30,
        factory_actor_refs: vec![],
    }
}

#[test]
fn valid_config_passes() {
    assert!(Config::validate_oauth_cfg(&good()).is_ok());
}

#[test]
fn loopback_http_is_allowed_for_stand() {
    let mut o = good();
    o.issuer = "http://127.0.0.1:8099".to_string();
    o.resource = "http://127.0.0.1:8099/mcp".to_string();
    assert!(Config::validate_oauth_cfg(&o).is_ok());
}

#[test]
fn plain_http_is_refused() {
    let mut o = good();
    o.issuer = "http://mcp.agent.uwuwu.net".to_string();
    o.resource = "http://mcp.agent.uwuwu.net/mcp".to_string();
    assert!(Config::validate_oauth_cfg(&o).is_err());
}

#[test]
fn lookalike_loopback_is_refused() {
    for host in [
        "127.0.0.1.evil.example",
        "localhost.evil.example",
        "127.0.0.1@evil.example",
        "[::1].evil.example",
    ] {
        let mut o = good();
        o.issuer = format!("http://{host}");
        o.resource = format!("http://{host}/mcp");
        assert!(Config::validate_oauth_cfg(&o).is_err(), "{host}");
    }
    let mut o = good();
    o.issuer = "http://[::1]:8099".to_string();
    o.resource = "http://[::1]:8099/mcp".to_string();
    assert!(Config::validate_oauth_cfg(&o).is_ok());
}

#[test]
fn resource_must_share_issuer_origin() {
    let mut o = good();
    o.resource = "https://other.example/mcp".to_string();
    assert!(Config::validate_oauth_cfg(&o).is_err());
}

#[test]
fn scopes_outside_fixed_list_are_refused() {
    let mut o = good();
    o.scopes = vec!["admin".to_string()];
    assert!(Config::validate_oauth_cfg(&o).is_err());
    let mut empty = good();
    empty.scopes = vec![];
    assert!(Config::validate_oauth_cfg(&empty).is_err());
}

#[test]
fn zero_limits_are_refused() {
    let mut o = good();
    o.register_limit = 0;
    assert!(Config::validate_oauth_cfg(&o).is_err());
    let mut o = good();
    o.client_ttl_days = 0;
    assert!(Config::validate_oauth_cfg(&o).is_err());
}

use super::*;
use serde_json::json;

fn runs(items: Value) -> Value {
    json!({ "check_runs": items })
}
fn statuses(items: Value) -> Value {
    json!({ "statuses": items })
}
fn ctx(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[test]
fn required_failed_is_red_with_url() {
    let body = runs(json!([{
        "name": "CI", "status": "completed", "conclusion": "failure",
        "started_at": "2026-12-15T00:00:00Z", "html_url": "https://example/run/1"
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Red {
            failed_required: vec!["CI".into()],
            run_urls: vec!["https://example/run/1".into()],
        }
    );
}

#[test]
fn required_in_progress_is_pending() {
    let body = runs(json!([{
        "name": "CI", "status": "in_progress", "conclusion": null,
        "started_at": "2026-12-15T00:00:00Z", "html_url": ""
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Pending
    );
}

#[test]
fn only_non_required_failed_is_green() {
    let body = runs(json!([
        { "name": "CI", "status": "completed", "conclusion": "success",
          "started_at": "2026-12-15T00:00:00Z", "html_url": "" },
        { "name": "CodeQL", "status": "completed", "conclusion": "failure",
          "started_at": "2026-12-15T00:00:00Z", "html_url": "" }
    ]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Green
    );
}

#[test]
fn external_status_failed_is_red() {
    let body = runs(json!([]));
    let st = statuses(json!([{
        "context": "ci/external", "state": "failure",
        "target_url": "https://example/status"
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["ci/external"]), &body, &st),
        MasterCiVerdict::Red {
            failed_required: vec!["ci/external".into()],
            run_urls: vec!["https://example/status".into()],
        }
    );
}

#[test]
fn missing_required_is_pending_not_green() {
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &runs(json!([])), &statuses(json!([]))),
        MasterCiVerdict::Pending
    );
}

#[test]
fn latest_run_wins_over_earlier_failure() {
    let body = runs(json!([
        { "name": "CI", "status": "completed", "conclusion": "failure",
          "started_at": "2026-12-15T00:00:00Z", "html_url": "old" },
        { "name": "CI", "status": "completed", "conclusion": "success",
          "started_at": "2026-12-15T01:00:00Z", "html_url": "" }
    ]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Green
    );
}

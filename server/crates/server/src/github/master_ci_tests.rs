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
fn failed_required_wins_over_pending_sibling() {
    // Red приоритетнее Pending: один упавший required уже красный
    // эпизод, второй ещё в работе его не отменяет (uwuwu#2492).
    let body = runs(json!([
        { "name": "CI", "status": "completed", "conclusion": "failure",
          "started_at": "2026-12-15T00:00:00Z", "html_url": "https://example/run/1" },
        { "name": "nightly", "status": "in_progress", "conclusion": null,
          "started_at": "2026-12-15T00:00:00Z", "html_url": "" }
    ]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI", "nightly"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Red {
            failed_required: vec!["CI".into()],
            run_urls: vec!["https://example/run/1".into()],
        }
    );
}

#[test]
fn latest_in_progress_run_masks_earlier_failure_as_pending() {
    // Свежайший ран имени ещё идёт — вердикт по нему, не по раннему падению.
    let body = runs(json!([
        { "name": "CI", "status": "completed", "conclusion": "failure",
          "started_at": "2026-12-15T00:00:00Z", "html_url": "old" },
        { "name": "CI", "status": "in_progress", "conclusion": null,
          "started_at": "2026-12-15T01:00:00Z", "html_url": "" }
    ]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Pending
    );
}

#[test]
fn cancelled_required_conclusion_is_red() {
    // Любая completed-конклюзия вне success/neutral/skipped — провал required.
    let body = runs(json!([{
        "name": "CI", "status": "completed", "conclusion": "cancelled",
        "started_at": "2026-12-15T00:00:00Z", "html_url": "https://example/run/9"
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["CI"]), &body, &statuses(json!([]))),
        MasterCiVerdict::Red {
            failed_required: vec!["CI".into()],
            run_urls: vec!["https://example/run/9".into()],
        }
    );
}

#[test]
fn external_status_success_is_green() {
    let st = statuses(json!([{
        "context": "ci/external", "state": "success", "target_url": ""
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["ci/external"]), &runs(json!([])), &st),
        MasterCiVerdict::Green
    );
}

#[test]
fn external_status_pending_is_pending() {
    let st = statuses(json!([{
        "context": "ci/external", "state": "pending", "target_url": ""
    }]));
    assert_eq!(
        classify_master_ci(&ctx(&["ci/external"]), &runs(json!([])), &st),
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

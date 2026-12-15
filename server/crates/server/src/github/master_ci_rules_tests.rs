use super::super::master_ci::classify_master_ci;
use super::*;
use serde_json::json;
use uwuwu_usecase::MasterCiVerdict;

fn some(names: &[&str]) -> Option<Vec<String>> {
    Some(names.iter().map(|s| s.to_string()).collect())
}
fn entry(name: &str) -> Value {
    json!({ "context": name })
}
fn required(contexts: Value) -> Value {
    json!({ "type": "required_status_checks",
            "parameters": { "required_status_checks": contexts } })
}
fn present(names: &[&str]) -> ClassicOutcome {
    ClassicOutcome::Present(names.iter().map(|s| s.to_string()).collect())
}
#[test]
fn well_formed_rule_yields_contexts() {
    let body = json!([required(json!([entry("A"), entry("B")]))]);
    assert_eq!(rules_required_contexts(&body), some(&["A", "B"]));
}
#[test]
fn well_formed_empty_list_is_some_empty() {
    let body = json!([required(json!([]))]);
    assert_eq!(rules_required_contexts(&body), Some(vec![]));
}
#[test]
fn no_required_rule_is_none() {
    assert_eq!(rules_required_contexts(&json!([])), None);
    let body = json!([{ "type": "creation" }, { "type": "pull_request" }]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn other_rule_types_ignored_regardless_of_parameters() {
    let body = json!([
        { "type": "creation", "parameters": "junk" },
        required(json!([entry("A")]))
    ]);
    assert_eq!(rules_required_contexts(&body), some(&["A"]));
}
#[test]
fn dedup_across_rules_preserves_first_order() {
    let body = json!([
        required(json!([entry("A"), entry("B")])),
        required(json!([entry("B"), entry("C")]))
    ]);
    assert_eq!(rules_required_contexts(&body), some(&["A", "B", "C"]));
}

// Битые формы (находка 1 раунда 1): каждая — отдельный пин с None.
#[test]
fn malformed_body_not_array_is_none() {
    assert_eq!(rules_required_contexts(&json!({ "type": "x" })), None);
    assert_eq!(rules_required_contexts(&Value::Null), None);
}
#[test]
fn malformed_element_not_object_is_none() {
    assert_eq!(rules_required_contexts(&json!(["junk"])), None);
}
#[test]
fn malformed_required_without_parameters_is_none() {
    let body = json!([{ "type": "required_status_checks" }]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_parameters_not_object_is_none() {
    let body = json!([{ "type": "required_status_checks", "parameters": [] }]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_checks_missing_is_none() {
    let body = json!([{ "type": "required_status_checks", "parameters": {} }]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_checks_not_array_is_none() {
    let body = json!([required(json!({ "context": "A" }))]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_entry_not_object_is_none() {
    let body = json!([required(json!(["A"]))]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_context_missing_is_none() {
    let body = json!([required(json!([{ "integration_id": 1 }]))]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_context_not_string_is_none() {
    let body = json!([required(json!([{ "context": 7 }]))]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_context_empty_is_none() {
    let body = json!([required(json!([entry("")]))]);
    assert_eq!(rules_required_contexts(&body), None);
}
#[test]
fn malformed_one_of_many_rules_is_none_wholesale() {
    let body = json!([
        required(json!([entry("A")])),
        { "type": "required_status_checks" }
    ]);
    assert_eq!(rules_required_contexts(&body), None);
}

// Резолюция (находка 2 раунда 1): полная матрица classic × rules.
#[test]
fn present_plus_answered_some_is_union_classic_first() {
    let got = resolve_required(
        present(&["A", "B"]),
        RulesOutcome::Answered(some(&["B", "C"])),
    );
    assert_eq!(got, Ok(some(&["A", "B", "C"])));
}
#[test]
fn present_plus_answered_none_is_classic() {
    let got = resolve_required(present(&["A"]), RulesOutcome::Answered(None));
    assert_eq!(got, Ok(some(&["A"])));
}
#[test]
fn present_plus_failed_degrades_to_classic() {
    let got = resolve_required(present(&["A"]), RulesOutcome::Failed("rules down".into()));
    assert_eq!(got, Ok(some(&["A"])));
}
#[test]
fn absent_plus_answered_some_is_rules() {
    let got = resolve_required(ClassicOutcome::Absent, RulesOutcome::Answered(some(&["B"])));
    assert_eq!(got, Ok(some(&["B"])));
    let empty = resolve_required(ClassicOutcome::Absent, RulesOutcome::Answered(Some(vec![])));
    assert_eq!(empty, Ok(Some(vec![])));
}
#[test]
fn absent_plus_answered_none_is_none() {
    let got = resolve_required(ClassicOutcome::Absent, RulesOutcome::Answered(None));
    assert_eq!(got, Ok(None));
}
#[test]
fn absent_plus_failed_is_err() {
    let got = resolve_required(
        ClassicOutcome::Absent,
        RulesOutcome::Failed("rules down".into()),
    );
    assert_eq!(got, Err("rules down".to_string()));
}
#[test]
fn failed_classic_is_err_regardless_of_rules() {
    let failed = || ClassicOutcome::Failed("classic down".into());
    assert_eq!(
        resolve_required(failed(), RulesOutcome::Answered(some(&["B"]))),
        Err("classic down".to_string())
    );
    assert_eq!(
        resolve_required(failed(), RulesOutcome::Failed("rules down".into())),
        Err("classic down".to_string())
    );
}

// Композиция: rules-фикстура до Red через классификатор.
#[test]
fn rules_fixture_failed_required_classifies_red() {
    let body = json!([required(json!([entry("B")]))]);
    let extracted = rules_required_contexts(&body);
    let contexts = resolve_required(ClassicOutcome::Absent, RulesOutcome::Answered(extracted))
        .expect("резолюция Absent x Answered(Some)")
        .expect("набор из rules есть");
    let runs = json!({ "check_runs": [{
        "name": "B", "status": "completed", "conclusion": "failure",
        "started_at": "2026-12-15T00:00:00Z", "html_url": "https://example/run/2"
    }] });
    assert_eq!(
        classify_master_ci(&contexts, &runs, &json!({ "statuses": [] })),
        MasterCiVerdict::Red {
            failed_required: vec!["B".into()],
            run_urls: vec!["https://example/run/2".into()],
        }
    );
}

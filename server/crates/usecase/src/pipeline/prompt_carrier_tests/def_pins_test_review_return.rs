//! Пины маршрута после `request_changes` тест-ревьюера (uwuwu#2148).
//! Инцидент foilcap#1847: тестер прочитал вердикт «возврат в Testing» как
//! адрес статуса, повторил «Testing» и оставил строку без закрывающего
//! перехода — петля пингов. Потеря любой из двух клауз в дефах делает пин
//! красным до мержа.

use super::{agent_doc, assert_clauses};

#[test]
fn test_review_request_changes_returns_to_testing_review() {
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "test reviewer `request_changes` → fix the remarks in your tests, push, publish the report, and set «Testing review» in the same turn (the delta round of the same reviewer)",
            "`Testing` — not a closing transition; the row is already at `Testing`, re-setting it does not wake the reviewer",
        ],
    );

    let reviewer = agent_doc("test-reviewer");
    assert_clauses(
        &reviewer,
        "test-reviewer",
        &[
            "**Маршрут после фикса:** High/Common → «Testing» тестеру на фикс, после фикса — «Testing review»",
            "Low-only → «Testing» с `verdict: \"approve\"`, после фикса — «Testing review»",
        ],
    );
}

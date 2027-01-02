//! Пины чистого предиката гейта доставки (#2610, S2): таблица
//! «нужна проба / отказ» и тексты отказа с рецептом.

use super::*;
use uwuwu_domain::Status as S;

#[test]
fn delivery_probe_needed_table() {
    // (explained, current, has_branch, pr_is_pull, needed)
    let cases = [
        (false, S::InProgress, true, false, true),
        (false, S::Todo, true, false, true),
        (false, S::UserReview, true, false, true),
        (true, S::InProgress, true, false, false),
        (false, S::Done, true, false, false),
        (false, S::InProgress, false, false, false),
        (false, S::InProgress, false, true, false),
        (false, S::InProgress, true, true, false),
        (true, S::Done, false, true, false),
    ];
    for (explained, current, branch, pull, expected) in cases {
        assert_eq!(
            delivery_probe_needed(explained, current, branch, pull, false),
            expected,
            "explained={explained} current={current:?} branch={branch} pull={pull}"
        );
    }
}

#[test]
fn delivery_refused_table() {
    let delivered = BranchDelivery::Delivered;
    let undelivered = BranchDelivery::Undelivered {
        ahead: 2,
        form: "local".to_string(),
        main: "master".to_string(),
    };
    let unknown = BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    };
    assert!(!delivery_refused(true, &delivered), "ahead=0 проходит");
    assert!(delivery_refused(true, &undelivered), "ahead>0 отказывает");
    assert!(delivery_refused(true, &unknown), "Unknown — fail-closed");
    assert!(!delivery_refused(false, &undelivered), "вне гейта не судим");
    assert!(!delivery_refused(false, &unknown), "вне гейта не судим");
    assert!(!delivery_refused(false, &delivered), "вне гейта не судим");
}

#[test]
fn delivery_refusal_texts_name_outcome_and_recipe() {
    let undelivered = BranchDelivery::Undelivered {
        ahead: 3,
        form: "remote".to_string(),
        main: "master".to_string(),
    };
    let text = delivery_refusal_text(2208, "work/task-2208", &undelivered);
    assert!(text.contains(DELIVERY_REFUSAL_MARK), "маркер: {text}");
    assert!(text.contains("work/task-2208"), "ветка: {text}");
    assert!(text.contains("ahead"), "ahead назван: {text}");
    assert!(text.contains('3'), "счёт назван: {text}");
    assert!(text.contains("form=remote"), "форма названа: {text}");
    assert!(text.contains("master"), "main назван: {text}");
    assert!(text.contains("PR"), "рецепт PR: {text}");
    assert!(text.contains("Review"), "рецепт Review: {text}");
    assert!(text.contains("not_planned"), "объяснённый выход: {text}");

    let unknown = BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    };
    let text = delivery_refusal_text(9, "feat", &unknown);
    assert!(text.contains(DELIVERY_REFUSAL_MARK), "маркер: {text}");
    assert!(text.contains("fetch"), "причина пробы названа: {text}");
    assert!(text.contains("fail-closed"), "fail-closed назван: {text}");
    assert!(text.contains("not_planned"), "объяснённый выход: {text}");
}

#[test]
fn docs_artifact_rows_skip_the_delivery_probe_3570() {
    // Слово владельца 02.01.2027 (uwuwu#3570): docs-строка с http(s)-артефактом
    // в PR-ячейке закрывается «Закрыть» без причины — ahead общих веток не судится.
    assert!(!delivery_probe_needed(
        false,
        S::UserReview,
        true,
        false,
        true
    ));
    assert!(!delivery_probe_needed(false, S::Todo, true, false, true));
    // Не docs или без артефакта — прежний гейт.
    assert!(delivery_probe_needed(
        false,
        S::UserReview,
        true,
        false,
        false
    ));
}

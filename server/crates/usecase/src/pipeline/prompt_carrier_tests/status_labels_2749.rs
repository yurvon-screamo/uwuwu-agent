//! Пины #2749 (тестер): слово статуса из методички Low-only маршрута
//! дословно уходит в `task_edit` — оно обязано разбираться производственным
//! путём `parse_status` (`Status::parse` → `names()`) в целевой статус,
//! а не в `Empty`. Инвариант `gate_pins` запрещает Debug-идентификаторы
//! вариантов, но не ловит «User Review» с пробелом и не пинит клаузу
//! корневого канона `AGENTS.md`; этот носитель закрывает обе дыры.

use super::{agent_doc, assert_clauses, repo_file};
use uwuwu_domain::Status;

/// #2749: Low-only маршрут lite/fast строк назван в носителях
/// контрактными метками `Review` и `In Progress`, и обе метки
/// парсятся в свои варианты.
#[test]
fn methodology_low_only_route_status_labels_parse_to_contract_statuses_2749() {
    // Arrange: клаузы всех трёх носителей, включая корневой канон.
    let agents_md = repo_file("AGENTS.md");
    let developer = agent_doc("developer");
    let reviewer = agent_doc("code-quality-reviewer");

    // Act + Assert: клаузы на месте дословно.
    // Якорь `; ` перед меткой: клауза без него матчится и на «User Review».
    assert_clauses(
        &agents_md,
        "AGENTS.md",
        &["; Review from In Progress after a Low-only round on a lite/fast row"],
    );
    assert_clauses(
        &developer,
        "developer",
        &[
            "you set **Review** yourself from In Progress",
            "Never set Review from In Progress on the first pass of a `lite`/`fast` row",
        ],
    );
    assert_clauses(
        &reviewer,
        "code-quality-reviewer",
        &[
            "sets `Review` themselves from `In Progress`",
            "сам ставит `Review` ребром In Progress → Review",
        ],
    );

    // Assert: слово из клаузы — вход производственного парсинга task_edit.
    assert_eq!(crate::parse_status("Review"), Status::UserReview);
    assert_eq!(crate::parse_status("In Progress"), Status::InProgress);
    assert_eq!(
        crate::parse_status(Status::UserReview.name()),
        Status::UserReview
    );
}

//! uwuwu#3267: рёбра Todo → Review и Analys → Review открыты только директ-строке.
//! Владелец, 28.12.2026: «Директ туду в ревью ок».

use super::{Depth, Status as S};

#[test]
fn todo_to_review_is_direct_only() {
    for (direct, depth) in [
        (false, Depth::Full),
        (false, Depth::Lite),
        (false, Depth::Fast),
        (true, Depth::Full),
        (true, Depth::Lite),
        (true, Depth::Fast),
    ] {
        assert_eq!(
            S::can_transition_with(S::Todo, S::UserReview, direct, depth),
            direct,
            "Todo→Review direct={direct} depth={depth:?}"
        );
    }
    // ответ владельца ребро не открывает
    for (direct, depth) in [(false, Depth::Full), (true, Depth::Lite)] {
        assert_eq!(
            S::can_transition_with_answer(
                S::Todo,
                S::UserReview,
                direct,
                depth,
                Some("ответ"),
                None
            ),
            direct
        );
        assert_eq!(
            S::can_transition_with_answer(S::Todo, S::UserReview, direct, depth, None, None),
            direct
        );
    }
    // из Analys ребро тоже директ-only (слово владельца 29.12.2026, инстанс origa#3252)
    for (direct, depth) in [
        (false, Depth::Full),
        (true, Depth::Full),
        (false, Depth::Fast),
    ] {
        assert_eq!(
            S::can_transition_with(S::Analys, S::UserReview, direct, depth),
            direct,
            "Analys→Review direct={direct} depth={depth:?}"
        );
    }
}

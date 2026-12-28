//! uwuwu#3267: ребро Todo → Review открыто только директ-строке.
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
    // из Analys ребра нет ни у какой строки: развилка владельца открыта (uwuwu#3267)
    assert!(!S::can_transition_with_answer(
        S::Analys,
        S::UserReview,
        true,
        Depth::Full,
        Some("ответ"),
        None
    ));
}

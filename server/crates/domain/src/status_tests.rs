//! Пины матрицы #2608: исчерпывающий перебор базы и overlay,
//! NA-выходы, ремонтные предикаты, акцент, имена.

use super::*;
use crate::task::{Depth, Status};
use Status as S;

const ALL15: [Status; 15] = [
    S::Draft,
    S::Analys,
    S::Todo,
    S::Design,
    S::ReviewPlan,
    S::InProgress,
    S::ReviewResult,
    S::Testing,
    S::ReviewTesting,
    S::UserReview,
    S::Done,
    S::NeedsAttention,
    S::Wait,
    S::Deleted,
    S::Empty,
];

fn base_edges() -> Vec<(Status, Status)> {
    vec![
        (S::Draft, S::Analys),
        (S::Draft, S::Wait),
        (S::Analys, S::Todo),
        (S::Analys, S::NeedsAttention),
        (S::Todo, S::Design),
        (S::Todo, S::NeedsAttention),
        (S::Todo, S::Wait),
        (S::Wait, S::Todo),
        (S::Wait, S::Analys),
        (S::Design, S::ReviewPlan),
        (S::Design, S::InProgress),
        (S::Design, S::NeedsAttention),
        (S::ReviewPlan, S::Design),
        (S::ReviewPlan, S::InProgress),
        (S::ReviewPlan, S::NeedsAttention),
        (S::InProgress, S::ReviewResult),
        (S::InProgress, S::Testing),
        (S::InProgress, S::NeedsAttention),
        (S::ReviewResult, S::InProgress),
        (S::ReviewResult, S::Testing),
        (S::ReviewResult, S::NeedsAttention),
        (S::Testing, S::UserReview),
        (S::Testing, S::ReviewTesting),
        (S::Testing, S::InProgress),
        (S::Testing, S::NeedsAttention),
        (S::ReviewTesting, S::UserReview),
        (S::ReviewTesting, S::Testing),
        (S::ReviewTesting, S::InProgress),
        (S::ReviewTesting, S::NeedsAttention),
        (S::UserReview, S::InProgress),
        (S::UserReview, S::NeedsAttention),
        (S::NeedsAttention, S::UserReview),
    ]
}

#[test]
fn base_matrix_exhaustive() {
    let edges = base_edges();
    for from in ALL15 {
        for to in ALL15 {
            let expected = from == to || edges.contains(&(from, to));
            assert_eq!(
                S::can_transition(from, to),
                expected,
                "base {from:?} → {to:?}"
            );
        }
    }
}

#[test]
fn overlay_matrix() {
    // Todo→InProgress только Fast/Direct; в Review из InProgress/
    // ReviewResult — Direct или короткая глубина; Testing коротким
    // закрыт; Design/ReviewPlan закрыты Direct/Fast.
    for (direct, depth) in [
        (false, Depth::Full),
        (false, Depth::Lite),
        (false, Depth::Fast),
        (true, Depth::Full),
        (true, Depth::Lite),
    ] {
        let short = depth.is_short();
        assert_eq!(
            S::can_transition_with(S::Todo, S::InProgress, direct, depth),
            direct || depth == Depth::Fast,
            "Todo→IP direct={direct} depth={depth:?}"
        );
        assert_eq!(
            S::can_transition_with(S::InProgress, S::UserReview, direct, depth),
            direct || short,
            "IP→UR direct={direct} depth={depth:?}"
        );
        assert_eq!(
            S::can_transition_with(S::ReviewResult, S::UserReview, direct, depth),
            direct || short,
            "RR→UR direct={direct} depth={depth:?}"
        );
        assert_eq!(
            S::can_transition_with(S::InProgress, S::Testing, direct, depth),
            !short && S::can_transition(S::InProgress, S::Testing),
            "IP→Testing direct={direct} depth={depth:?}"
        );
        let design_open = !(direct || depth == Depth::Fast);
        assert_eq!(
            S::can_transition_with(S::Todo, S::Design, direct, depth),
            design_open,
            "Todo→Design direct={direct} depth={depth:?}"
        );
    }
    // убранные рёбра старой матрицы
    for (from, to) in [
        (S::Analys, S::InProgress),
        (S::InProgress, S::ReviewPlan),
        (S::Todo, S::Analys),
        (S::Wait, S::InProgress),
        (S::InProgress, S::Wait),
        (S::Testing, S::Wait),
        (S::ReviewTesting, S::ReviewResult),
        (S::Draft, S::Todo),
        (S::Draft, S::InProgress),
    ] {
        for (direct, depth) in [(false, Depth::Full), (true, Depth::Lite)] {
            assert!(
                !S::can_transition_with(from, to, direct, depth),
                "{from:?} → {to:?} убрано"
            );
            assert!(
                !S::can_transition_with_answer(from, to, direct, depth, Some("ответ"), None),
                "{from:?} → {to:?} не воскрешается ответом"
            );
        }
    }
}

#[test]
fn needs_attention_exits() {
    let a = Some("владелец: продолжай");
    // NA→UserReview всегда, без ответа и с любым prev
    for prev in [None, Some(S::Testing), Some(S::Done)] {
        assert!(S::can_transition_with_answer(
            S::NeedsAttention,
            S::UserReview,
            false,
            Depth::Full,
            None,
            prev
        ));
        assert!(!S::reason_required(S::NeedsAttention, S::UserReview, prev));
    }
    // известный источник: только в него и только с ответом
    for src in [S::Testing, S::InProgress, S::UserReview, S::Analys] {
        assert!(S::can_transition_with_answer(
            S::NeedsAttention,
            src,
            false,
            Depth::Full,
            a,
            Some(src)
        ));
        // UserReview-источник: дверь без окна поглощает цель-источник
        assert_eq!(
            S::reason_required(S::NeedsAttention, src, Some(src)),
            src != S::UserReview
        );
        assert_eq!(
            S::can_transition_with_answer(
                S::NeedsAttention,
                src,
                false,
                Depth::Full,
                None,
                Some(src)
            ),
            src == S::UserReview
        );
        assert_eq!(
            S::can_transition_with_answer(
                S::NeedsAttention,
                src,
                false,
                Depth::Full,
                Some("  "),
                Some(src)
            ),
            src == S::UserReview
        );
    }
    assert!(!S::can_transition_with_answer(
        S::NeedsAttention,
        S::InProgress,
        false,
        Depth::Full,
        a,
        Some(S::Testing)
    ));
    // неизвестный/невалидный источник: resume-набор с ответом
    for prev in [None, Some(S::Done), Some(S::Deleted), Some(S::Empty)] {
        assert!(
            S::can_transition_with_answer(
                S::NeedsAttention,
                S::Testing,
                false,
                Depth::Full,
                a,
                prev
            ),
            "prev={prev:?}"
        );
        assert!(!S::can_transition_with_answer(
            S::NeedsAttention,
            S::Testing,
            false,
            Depth::Full,
            None,
            prev
        ));
        assert!(!S::can_transition_with_answer(
            S::NeedsAttention,
            S::Todo,
            false,
            Depth::Full,
            a,
            prev
        ));
        assert!(!S::can_transition_with_answer(
            S::NeedsAttention,
            S::Done,
            false,
            Depth::Full,
            a,
            prev
        ));
    }
    // вход в дизайн-стадии запрещён Direct/Fast и на resume (#2608 ревью)
    assert!(!S::can_transition_with_answer(
        S::NeedsAttention,
        S::Design,
        true,
        Depth::Full,
        a,
        Some(S::Design)
    ));
    assert!(!S::can_transition_with_answer(
        S::NeedsAttention,
        S::ReviewPlan,
        false,
        Depth::Fast,
        a,
        None
    ));
    assert!(S::can_transition_with_answer(
        S::NeedsAttention,
        S::Design,
        false,
        Depth::Lite,
        a,
        Some(S::Design)
    ));
    // базовые NA→InProgress/Analys без ответа удалены из базы
    assert!(!S::can_transition(S::NeedsAttention, S::InProgress));
    assert!(!S::can_transition(S::NeedsAttention, S::Analys));
}

#[test]
fn reason_windows_and_draft() {
    // Draft→Analys — база без слова владельца; подъём в Todo/IP закрыт
    assert!(S::can_transition_with_answer(
        S::Draft,
        S::Analys,
        false,
        Depth::Full,
        None,
        None
    ));
    assert!(S::can_transition_with_answer(
        S::Draft,
        S::Wait,
        false,
        Depth::Full,
        None,
        None
    ));
    assert!(!S::can_transition_with_answer(
        S::Draft,
        S::Todo,
        false,
        Depth::Full,
        Some("подними"),
        None
    ));
    // UserReview→InProgress только с причиной
    assert!(!S::can_transition_with_answer(
        S::UserReview,
        S::InProgress,
        false,
        Depth::Full,
        None,
        None
    ));
    assert!(S::can_transition_with_answer(
        S::UserReview,
        S::InProgress,
        false,
        Depth::Full,
        Some("доработай"),
        None
    ));
    assert!(S::reason_required(S::UserReview, S::InProgress, None));
    assert!(!S::reason_required(S::UserReview, S::NeedsAttention, None));
    assert!(!S::reason_required(S::InProgress, S::ReviewResult, None));
}

#[test]
fn repair_predicates() {
    // can_delete: любой, кроме Deleted, только с причиной
    for from in ALL15 {
        assert_eq!(S::can_delete(from, true), from != S::Deleted, "{from:?}");
        assert!(!S::can_delete(from, false), "{from:?} без причины");
    }
    // MCP-удаление идёт тем же судьёй
    assert!(S::can_transition_with_answer(
        S::InProgress,
        S::Deleted,
        false,
        Depth::Full,
        Some("дубль"),
        None
    ));
    assert!(!S::can_transition_with_answer(
        S::InProgress,
        S::Deleted,
        false,
        Depth::Full,
        None,
        None
    ));
    assert!(!S::can_transition_with_answer(
        S::Deleted,
        S::Todo,
        false,
        Depth::Full,
        Some("x"),
        None
    ));
    // can_close — список кнопки
    for (from, yes) in [
        (S::Todo, true),
        (S::Wait, true),
        (S::NeedsAttention, true),
        (S::UserReview, true),
        (S::InProgress, false),
        (S::Analys, false),
        (S::Done, false),
        (S::Draft, false),
    ] {
        assert_eq!(S::can_close(from), yes, "{from:?}");
    }
    // can_close_rejected (#3089): список кнопки + Analys для not_planned
    for (from, yes) in [
        (S::Analys, true),
        (S::InProgress, false),
        (S::Testing, false),
        (S::Todo, true),
    ] {
        assert_eq!(S::can_close_rejected(from), yes, "{from:?}");
    }
    // can_reopen: только Done с причиной (Deleted — свой Restore)
    assert!(S::can_reopen(S::Done, true));
    assert!(!S::can_reopen(S::Done, false));
    assert!(!S::can_reopen(S::Deleted, true));
    assert!(!S::can_reopen(S::Todo, true));
    // can_restore
    assert!(S::can_restore(S::Deleted, S::Testing, Some(S::Testing)));
    assert!(!S::can_restore(S::Deleted, S::Todo, Some(S::Testing)));
    assert!(S::can_restore(S::Deleted, S::Todo, None));
    assert!(
        S::can_restore(S::Deleted, S::Todo, Some(S::Deleted)),
        "prev=Deleted невалиден — фолбэк Todo"
    );
    assert!(!S::can_restore(S::Deleted, S::Testing, None));
    assert!(S::can_restore(S::Deleted, S::Done, Some(S::Done)));
    assert!(!S::can_restore(S::Todo, S::Todo, None));
    assert!(!S::can_restore(S::Deleted, S::Deleted, Some(S::Deleted)));
    // Done — не ребро базы и не через with_answer
    assert!(!S::can_transition_with_answer(
        S::UserReview,
        S::Done,
        false,
        Depth::Full,
        Some("x"),
        None
    ));
    assert!(!S::can_transition_with_answer(
        S::Done,
        S::InProgress,
        false,
        Depth::Full,
        Some("x"),
        None
    ));
}

#[test]
fn primary_action_table() {
    use PrimaryAction as P;
    let f = Depth::Full;
    assert_eq!(
        S::primary_action(S::Draft, false, f, None),
        Some(P::GoTo(S::Analys))
    );
    assert_eq!(
        S::primary_action(S::Analys, false, f, None),
        Some(P::GoTo(S::Todo))
    );
    assert_eq!(
        S::primary_action(S::Todo, false, f, None),
        Some(P::GoTo(S::Design))
    );
    assert_eq!(
        S::primary_action(S::Todo, true, f, None),
        Some(P::GoTo(S::InProgress))
    );
    assert_eq!(
        S::primary_action(S::Todo, false, Depth::Fast, None),
        Some(P::GoTo(S::InProgress))
    );
    assert_eq!(
        S::primary_action(S::Wait, false, f, None),
        Some(P::GoTo(S::Todo))
    );
    assert_eq!(
        S::primary_action(S::Design, false, f, None),
        Some(P::GoTo(S::ReviewPlan))
    );
    assert_eq!(
        S::primary_action(S::ReviewPlan, false, f, None),
        Some(P::GoTo(S::InProgress))
    );
    assert_eq!(
        S::primary_action(S::InProgress, false, f, None),
        Some(P::GoTo(S::ReviewResult))
    );
    assert_eq!(
        S::primary_action(S::InProgress, true, f, None),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::InProgress, false, Depth::Lite, None),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::ReviewResult, false, Depth::Lite, None),
        None
    );
    assert_eq!(S::primary_action(S::ReviewResult, false, f, None), None);
    assert_eq!(
        S::primary_action(S::Testing, false, f, None),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::ReviewTesting, false, f, None),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::UserReview, false, f, None),
        Some(P::Close)
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, f, Some(S::Testing)),
        Some(P::GoTo(S::Testing))
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, f, None),
        Some(P::ResumePicker)
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, f, Some(S::Done)),
        Some(P::ResumePicker)
    );
    // источник-дизайн при Direct/Fast запрещён судьёй — акцент на двери
    assert_eq!(
        S::primary_action(S::NeedsAttention, true, f, Some(S::Design)),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, Depth::Fast, Some(S::ReviewPlan)),
        Some(P::GoTo(S::UserReview))
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, Depth::Lite, Some(S::Design)),
        Some(P::GoTo(S::Design))
    );
    assert_eq!(S::primary_action(S::Done, false, f, None), None);
    assert_eq!(S::primary_action(S::Deleted, false, f, None), None);
    // Инвариант (#2608 tester): залитая GoTo-цель обязана быть
    // разрешена судьёй перехода при тех же классах — для всех
    // комбинаций from × direct × depth × prev.
    for from in S::ALL {
        for direct in [false, true] {
            for depth in [Depth::Full, Depth::Lite, Depth::Fast] {
                for prev in [
                    None,
                    Some(S::Design),
                    Some(S::ReviewPlan),
                    Some(S::UserReview),
                ] {
                    if let Some(P::GoTo(to)) = S::primary_action(from, direct, depth, prev) {
                        assert!(
                            S::can_transition_with(from, to, direct, depth)
                                || (from == S::NeedsAttention
                                    && S::can_transition_with_answer(
                                        from,
                                        to,
                                        direct,
                                        depth,
                                        Some("ответ"),
                                        prev,
                                    )),
                            "залитая цель запрещена судьёй: {from:?} → {to:?} direct={direct} depth={depth:?} prev={prev:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn names_roundtrip_and_guards() {
    assert_eq!(S::ALL.len(), 14);
    // Легаси-имя вне ALL читается своим вариантом (#2981).
    assert_eq!(
        S::parse_strict("Review Analys"),
        None,
        "статус удалён (#2984)"
    );
    for s in S::ALL {
        assert_eq!(S::parse(s.name()), s, "{s:?}");
        assert_eq!(s.names().first().copied(), Some(s.name()), "{s:?}");
        assert_eq!(S::parse_strict(s.name()), Some(s));
    }
    assert_eq!(S::parse("Ревью плана"), S::ReviewPlan);
    assert_eq!(S::parse("Вейт"), S::Wait);
    assert_eq!(S::parse("мусор"), S::Empty);
    assert_eq!(S::parse_strict("мусор"), None);
    assert_eq!(S::Empty.name(), "");
    assert!(S::Empty.names().is_empty());
    // молчаливое закрытие
    let probe = SilentCloseProbe {
        not_planned: false,
        reason_present: false,
        current: S::Todo,
        has_pr: false,
        has_branch: false,
        result_empty: true,
    };
    assert!(S::silent_close_refused(probe));
    assert!(!S::silent_close_refused(SilentCloseProbe {
        has_branch: true,
        ..probe
    }));
    assert!(!S::silent_close_refused(SilentCloseProbe {
        reason_present: true,
        ..probe
    }));
    assert!(!S::silent_close_refused(SilentCloseProbe {
        current: S::Done,
        ..probe
    }));
    // предохранитель Review
    assert!(S::review_entry_refused(
        S::UserReview,
        S::Testing,
        true,
        false
    ));
    assert!(!S::review_entry_refused(
        S::UserReview,
        S::Testing,
        true,
        true
    ));
    assert!(!S::review_entry_refused(
        S::UserReview,
        S::Testing,
        false,
        false
    ));
    assert!(!S::review_entry_refused(
        S::UserReview,
        S::UserReview,
        true,
        false
    ));
    assert!(!S::review_entry_refused(
        S::InProgress,
        S::Testing,
        true,
        false
    ));
}

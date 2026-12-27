//! Мастер-пара fast-задач (uwuwu#3258): доменные предикаты строк пары.
//! Методов на `Task` нет — task.rs у потолка канона размеров (uwuwu#2333).

use crate::{Slot, Task};

/// Строка мастер-пары fast-задач (US-1): глубина Fast без флага direct —
/// direct-строка идёт контуром поручения, пара её не принимает.
pub fn is_fast_row(task: &Task) -> bool {
    task.depth() == crate::Depth::Fast && !task.direct()
}

/// Есть ли у строки сессия хоть одного слота стадии: заявленная ячейка
/// означает построчный контур (своя сессия строки), пара такую строку
/// принимает, только когда ячейки пусты (правило 2 плана #3258).
pub fn has_stage_session(task: &Task) -> bool {
    Slot::ALL
        .iter()
        .any(|slot| task.session_of(*slot).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Depth, SessionRef, Status};

    #[test]
    fn fast_row_is_fast_depth_without_direct() {
        let mut t = Task::new(1, "t".into(), Status::InProgress);
        t.set_depth(Depth::Fast);
        assert!(is_fast_row(&t), "Fast без direct — строка пары");
        t.set_direct(true);
        assert!(!is_fast_row(&t), "direct-строка паре не принадлежит");
        t.set_direct(false);
        t.set_depth(Depth::Lite);
        assert!(!is_fast_row(&t), "Lite идёт построчным контуром");
    }

    #[test]
    fn stage_session_marks_per_row_contour() {
        let mut t = Task::new(1, "t".into(), Status::ReviewResult);
        assert!(!has_stage_session(&t));
        t.claim(Slot::Dev, SessionRef::parse("ses_a").unwrap())
            .unwrap();
        assert!(
            has_stage_session(&t),
            "живая ячейка дева переживает стадию — строка доигрывается построчно"
        );
    }
}

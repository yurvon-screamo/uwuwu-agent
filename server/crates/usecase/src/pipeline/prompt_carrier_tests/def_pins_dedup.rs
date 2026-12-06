//! Пины дедуп-срезов шага 5 методички дримера (uwuwu#2013).
//! Клауза живёт в `agents/dreamer.md`; удаление или переформулировка
//! любой фразы должна сделать пин красным.

use super::{agent_doc, assert_clauses};

#[test]
fn dreamer_dedup_slices_and_dates_are_pinned() {
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "read only the `^## ` and `^### `",
            "If a heading contains the planned title",
            "read those sections",
            "the last 8000 characters of the last section",
            "Read the whole article only to create a new article",
            "Write a new article per mechanism",
            "Write each observation date with its zone",
        ],
    );
}

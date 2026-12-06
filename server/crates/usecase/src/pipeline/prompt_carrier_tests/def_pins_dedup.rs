//! Пины дедуп-срезов шага 5 методички дримера (uwuwu#2013).
//! Клауза живёт в `agents/dreamer.md`; удаление или переформулировка
//! любой смысловой части должна сделать пин красным. Переносы строк
//! свёртываются: пин держит текст целиком, а не отдельные фразы.

use super::{agent_doc, assert_clauses};

/// Свёртка пробелов: markdown-переносы не несут смысла.
fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn dreamer_dedup_slices_and_dates_are_pinned() {
    let dreamer = flat(&agent_doc("dreamer"));
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "In Code Mode, read only the `^## ` and `^### ` headings.",
            "If a heading contains the planned title (ignore case and punctuation), read those sections alone.",
            "Otherwise read the last 8000 characters of the last section and mark the cut.",
            "Return these slices, not the whole doc.",
            "Read the whole article only to create a new article.",
            "Write a new article per mechanism; keep observations as dated sections.",
            "Write each observation date with its zone: UTC for dumps, logs and `opencode.db`; JST only with the `JST` mark.",
        ],
    );
}

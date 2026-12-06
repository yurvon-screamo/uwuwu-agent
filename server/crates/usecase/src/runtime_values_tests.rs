//! uwuwu#1798: поведенческий контракт типизированного снимка.
//! Смена значения ключа меняет результат потребителя без правки кода —
//! оверрайд поток-локальный, гард снимает его при выходе из теста.

use crate::runtime_values::{override_for_test, RuntimeValues};
use crate::{chunk_reply, gist_of};

fn shifted(mut f: impl FnMut(&mut RuntimeValues)) -> impl Drop {
    let mut values = crate::runtime_values::test_values();
    f(&mut values);
    override_for_test(values)
}

#[test]
fn chunk_reply_follows_overridden_limit() {
    let text = "a".repeat(60);
    let base = chunk_reply(&text);
    assert_eq!(base.len(), 1);
    let _guard = shifted(|v| v.chunk_reply_chars = 10);
    let cut = chunk_reply(&text);
    assert!(cut.len() > 1, "уменьшение лимита дробит reply");
    assert!(cut.iter().all(|c| c.chars().count() <= 10));
}

#[test]
fn gist_follows_overridden_glyph_cap() {
    let body = "x".repeat(40);
    let base = gist_of(&body);
    assert_eq!(base.chars().count(), 40);
    let _guard = shifted(|v| v.goal_gist_glyphs = 10);
    let cut = gist_of(&body);
    assert_eq!(cut.chars().count(), 11, "10 глифов plus «…»");
    assert!(cut.ends_with('…'));
}

#[test]
fn override_is_thread_local_and_guard_restores_it() {
    let before = crate::runtime_values::chunk_reply_chars();
    {
        let _guard = shifted(|v| v.chunk_reply_chars = before + 7);
        assert_eq!(crate::runtime_values::chunk_reply_chars(), before + 7);
    }
    assert_eq!(crate::runtime_values::chunk_reply_chars(), before);
}

//! Пины рецепта `session` на прямом `task_comment` (uwuwu#2791, UC-178/#2682):
//! фабричный клиент `opencode` отклоняет прямой пост без валидного `ses_…`
//! до записи, поэтому инструкции резидентных сессий обязаны назвать параметр
//! и рецепт его литерала. Клаузы живут в корневом каноне `AGENTS.md` и
//! методичке дримера `agents/dreamer.md`; их потеря или переформулировка
//! краснит пин до мержа.

use super::{agent_doc, assert_clauses, repo_file};

/// #2791: общая клауза прямого `task_comment` в `AGENTS.md` — параметр
/// `session` литералом из shell, отказ фабричного клиента назван.
#[test]
fn agents_md_pins_session_literal_for_direct_task_comment_2791() {
    let agents_md = repo_file("AGENTS.md");
    assert_clauses(
        &agents_md,
        "AGENTS.md",
        &["every direct `task_comment` post (inline `text`) passes `session` — the literal from the shell `echo $OPENCODE_SESSION_ID` (a factory-client post without it is refused before writing, #2682)"],
    );
}

/// #2789: `AGENTS.md` называет `session` в фабричном `task_edit` с
/// `owner_answer` — без клаузы каждый резидентный агент ловит отказ
/// `edit.session_required` на первом же снятии Needs attention.
#[test]
fn agents_md_pins_session_in_factory_task_edit_with_owner_answer_2789() {
    let agents_md = repo_file("AGENTS.md");
    assert_clauses(
        &agents_md,
        "AGENTS.md",
        &["a factory `task_edit` carrying `owner_answer` passes `session` in the same call — refused before writing without a valid one, #2789"],
    );
}

/// #2791: `agents/dreamer.md` называет вызов `instance comment` с параметром
/// `session` и рецепт shell; переносы строк свёртываются (прецедент `def_pins_dedup`).
#[test]
fn dreamer_def_pins_session_literal_for_instance_comment_2791() {
    let dreamer = agent_doc("dreamer");
    let flat = dreamer.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_clauses(
        &flat,
        "dreamer",
        &["a pattern task already lives → no duplicate: an instance comment into it («повтор: <rowId> — <суть>») via `uwuwu_task_comment({number, text, session})` — `session` is the literal from the shell `echo $OPENCODE_SESSION_ID` (the dreamer spawn prompt carries no session literal) + a registry record with «повтор задачи <id>»."],
    );
}

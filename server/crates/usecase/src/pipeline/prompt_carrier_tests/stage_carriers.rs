//! Пины серверных носителей: то, что сервер шлёт сам — маркеры стадий
//! `STAGE_PROMPTS`, контракт спавна и волны аналитика. Потеря маркера,
//! указателя на деф или данных задачи в промпте должна сделать пин
//! красным.

use crate::pipeline::actions::{spawn_prompt, STAGE_PROMPTS};
use crate::pipeline::analyst::analyst_prompt;
use crate::pipeline::analyst_review::analyst_review_prompt;
use crate::pipeline::stall_action::soft_ping_prompt;
use crate::pipeline::tick::BoardPlan;
use uwuwu_domain::{Slot, Status, Task};

const BOARD: &str = "BOARD-1647";
const PROJECT: &str = "proj-1647";

fn board() -> BoardPlan {
    BoardPlan {
        board: BOARD.into(),
        project: PROJECT.into(),
        repo: "a/c".into(),
        checkout: "/tmp/checkout".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
    }
}

#[test]
fn turn_contract_names_the_question_to_another_role() {
    // #2007: третий легальный выход хода во всех трёх носителях контракта —
    // спросил другую роль задачи и завершил ход, ответ придёт wakeup'ом.
    let task = Task::new(7, "t".into(), Status::Design);
    let carriers = [
        ("spawn", spawn_prompt(&board(), &task, Slot::Dev, "ses_pin")),
        (
            "soft ping",
            soft_ping_prompt(&board(), 7, Status::Design, Slot::Dev, false),
        ),
        (
            "tester re-entry",
            crate::pipeline::actions::tester_reentry_prompt(7),
        ),
    ];
    for (name, text) in carriers {
        assert!(
            text.contains("task_ask"),
            "{name}: третье ребро хода (task_ask) потеряно"
        );
    }
}

#[test]
fn stage_markers_are_unambiguous() {
    let markers: Vec<&str> = STAGE_PROMPTS.iter().map(|(_, m)| *m).collect();
    for (i, left) in markers.iter().enumerate() {
        for right in markers.iter().skip(i + 1) {
            assert!(!left.contains(right) && !right.contains(left));
        }
        let status_names = [
            "Draft",
            "Analys",
            "Review Analys",
            "Todo",
            "Design",
            "Plan review",
            "In Progress",
            "Result review",
            "Testing",
            "Testing review",
            "Review",
            "Done",
            "Needs attention",
            "Wait",
            "Deleted",
        ];
        assert!(!status_names.contains(left));
    }
    assert_eq!(markers.len(), 6);
}

#[test]
fn spawn_prompt_carries_data_marker_pointer_and_contract() {
    let task = Task::new(7, "t".into(), Status::Design);
    let prompt = spawn_prompt(&board(), &task, uwuwu_domain::Slot::Design, "ses_pin");

    assert!(prompt.contains("#7") && prompt.contains(BOARD) && prompt.contains(PROJECT));
    assert!(prompt.contains("stage=developer/design"));
    assert!(prompt.contains("Methodology: agents/developer.md"));
    assert!(prompt.contains("SLEEPS after the reply"));
    // Элементы четвёртого пункта Turn contract (uwuwu#2316): живой фон,
    // запрет foreground sleep, запрет отцепления, рестарт serve, граница часа.
    assert!(prompt.contains("still running in the tool's background mode"));
    assert!(prompt.contains("Waiting is never foreground `sleep`"));
    assert!(prompt.contains("a polling loop"));
    assert!(prompt.contains("`nohup ... &`): those forms have no completion notification"));
    assert!(prompt.contains("lives only while serve"));
    assert!(prompt.contains("longer than an hour is split into parts"));
    assert!(
        prompt.contains("tools.uwuwu.person_show()")
            && prompt.contains("tools.uwuwu.docs_read({slug:")
    );
}

/// #2695 (решение владельца А, срез 3): спавн-промпт тестера ведёт за
/// вердиктом ревьюера в канал dev; промпты прочих слотов указателя нет.
#[test]
fn spawn_prompt_tester_points_at_reviewer_verdict_in_dev_channel() {
    let task = Task::new(7, "t".into(), Status::Design);
    let hint = "reviewer verdict of this round is in the \"dev\" channel";
    let prompt = spawn_prompt(&board(), &task, Slot::Test, "ses_pin");
    assert!(
        prompt.contains(hint),
        "спавн тестера обязан вести за вердиктом ревьюера в канал dev: {prompt}"
    );
    assert!(
        prompt.contains("comments_channel: \"dev\""),
        "указатель называет чтение канала dev явно: {prompt}"
    );
    for slot in [
        Slot::Design,
        Slot::Dev,
        Slot::PlanReview,
        Slot::ResultReview,
        Slot::TestReview,
    ] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");
        assert!(
            !prompt.contains(hint),
            "{slot:?}: указатель на вердикт — только слоту Test"
        );
    }
}

#[test]
fn spawn_prompt_names_worktree_agents_md_priority() {
    // #2321 (срез 3Б): в промпте фабричной сессии живут две копии
    // AGENTS.md; приоритет копии ворктри назван в общем шаблоне.
    let task = Task::new(7, "t".into(), Status::Design);
    let clause = "AGENTS.md priority (#2321): the task-worktree copy is canonical; the global master copy may lag — on conflict the worktree copy wins.";
    for slot in [
        Slot::Design,
        Slot::Dev,
        Slot::PlanReview,
        Slot::ResultReview,
        Slot::Test,
        Slot::TestReview,
    ] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");
        assert!(
            prompt.contains(clause),
            "{slot:?}: строка приоритета ворктри потеряна"
        );
    }
}

#[test]
fn spawn_prompt_tool_examples_name_the_board_project() {
    let task = Task::new(7, "t".into(), Status::Design);
    for slot in [Slot::Design, Slot::Dev] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");
        assert!(
            prompt.contains(&format!(
                "tools.uwuwu.task_edit({{number: 7, project: \"{PROJECT}\", status:"
            )),
            "{slot:?}: статусный вызов обязан нести проект доски"
        );
        assert!(
            prompt.contains(&format!(
                "tools.uwuwu.task_get({{number: 7, project: \"{PROJECT}\"}})"
            )),
            "{slot:?}: карточка читается с доски проекта"
        );
    }
}

#[test]
fn spawn_prompt_examples_use_code_mode_call_form() {
    let task = Task::new(7, "t".into(), Status::Design);
    let prompt = spawn_prompt(&board(), &task, Slot::Dev, "ses_pin");

    for call in [
        "tools.uwuwu.task_get({number: 7, project:",
        "tools.uwuwu.person_show()",
        "tools.uwuwu.docs_read({slug:",
        "tools.uwuwu.task_edit({number: 7, project:",
        "tools.uwuwu.task_comment({number: 7, text:",
        "tools.uwuwu.task_claim({number: 7, session:",
        // #2682: образец task_comment несёт литерал сессии спавна —
        // прямой пост фабричного клиента без неё отклоняется сервером
        "task_comment({number: 7, text: …, session: \"ses_pin\"})",
    ] {
        assert!(
            prompt.contains(call),
            "пример в форме Code Mode потерян: {call}"
        );
    }
    for bare in [
        "uwuwu_task_edit {",
        "uwuwu_task_get {",
        "uwuwu_person_show",
        "uwuwu_docs_read {",
        "uwuwu_task_comment",
        "uwuwu_task_claim {",
    ] {
        assert!(
            !prompt.contains(bare),
            "голое MCP-имя в примере вызова: {bare}"
        );
    }
}

#[test]
fn spawn_prompt_lists_project_docs_folder() {
    let task = Task::new(7, "t".into(), Status::Design);
    let prompt = spawn_prompt(&board(), &task, Slot::Design, "ses_pin");

    assert!(
        prompt.contains("tools.uwuwu.docs_ls({path: \"Projects/proj-1647\"})"),
        "spawn prompt must point to the project docs folder"
    );
    assert!(
        !prompt.contains("Deployment"),
        "spawn prompt must not pin a doc name absent from the wiki"
    );
}

#[test]
fn spawn_prompt_claim_hint_only_for_dev_family() {
    let task = Task::new(7, "t".into(), Status::Design);
    for slot in [Slot::Design, Slot::Dev] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");
        assert!(
            prompt.contains("task_claim"),
            "{slot:?}: дев-слот обязан уметь занять сессию"
        );
    }
    for slot in [
        Slot::PlanReview,
        Slot::ResultReview,
        Slot::Test,
        Slot::TestReview,
    ] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");
        assert!(
            !prompt.contains("task_claim"),
            "{slot:?}: ревью- и тест-слоту заявка дев-слота не нужна — сессию пишет фабрика"
        );
    }
}

#[test]
fn spawn_prompt_claim_hint_names_the_session_literal() {
    // #2116: плейсхолдер «your ses_…» заставляет агента вычислять id в Code
    // Mode, где нет process.env, — и валит весь первый батч вызовов.
    let task = Task::new(7, "t".into(), Status::Design);
    let session = "ses_pin";

    for slot in [Slot::Design, Slot::Dev] {
        let prompt = spawn_prompt(&board(), &task, slot, "ses_pin");

        assert!(
            prompt.contains(&format!(
                "tools.uwuwu.task_claim({{number: 7, session: \"{session}\"}})"
            )),
            "{slot:?}: пример заявки обязан нести литерал id сессии"
        );
        assert!(
            !prompt.contains("your ses_") && !prompt.contains("process.env"),
            "{slot:?}: в промпте не осталось плейсхолдера, который нельзя вычислить в Code Mode"
        );
    }
}

#[test]
fn analyst_waves_point_to_their_defs_and_keep_owner_answer() {
    let task = Task::new(9, "t".into(), Status::Analys);
    let wave = analyst_prompt("p", &[&task]);
    let wave_review = analyst_review_prompt("p", &[&task]);

    assert!(wave.contains("Methodology: agents/analyst.md"));
    assert!(wave_review.contains("Methodology: agents/analyst-reviewer.md"));
    assert!(wave.contains("Analytics wave") && wave_review.contains("Analytics review"));
    for prompt in [&wave, &wave_review] {
        assert!(prompt.contains("owner_answer") && prompt.contains("verbatim"));
        // #2788: канон вызывающего под серверный релей (#2733) — слово
        // постит сервер, своей копии нет; ветки (б) и (в) на месте.
        for fragment in [
            "the server itself posts the reply verbatim",
            "do not post your own copy",
            "NOT relayed",
            "you record as a comment in the user channel as before",
        ] {
            assert!(
                prompt.contains(fragment),
                "волна потеряла канон релея «{fragment}»: {prompt}"
            );
        }
        for stale in ["body/thread", "body or thread"] {
            assert!(
                !prompt.contains(stale),
                "волна вернула пре-пост «{stale}»: {prompt}"
            );
        }
        // #2605: волна обязана передать session — иначе сервер не
        // разрешит автора комментария в роль волны.
        assert!(
            prompt.contains("Pass session (echo $OPENCODE_SESSION_ID)"),
            "промпт волны не велит передавать session: {prompt}"
        );
        // #2789: та же сессия — в task_edit с owner_answer фабричной волны.
        assert!(
            prompt.contains(
                "with owner_answer but no valid session is refused before the mutation (#2789)"
            ),
            "промпт волны не велит session в task_edit с owner_answer: {prompt}"
        );
    }
}

#[test]
fn soft_ping_example_names_the_board_project_in_code_mode_call() {
    let prompt = soft_ping_prompt(&board(), 7, Status::Testing, Slot::Test, false);

    assert!(prompt.contains(&format!(
        "tools.uwuwu.task_edit({{number: 7, project: \"{PROJECT}\", status: <next stage>}})"
    )));
    assert!(!prompt.contains("uwuwu_task_edit {"));
}

#[test]
fn soft_ping_names_current_status_as_non_closing() {
    let prompt = soft_ping_prompt(&board(), 7, Status::Testing, Slot::Test, false);

    assert!(
        prompt.contains("status «Testing»"),
        "мягкий пинг не называет текущий статус строки: {prompt}"
    );
    assert!(
        prompt.contains("that status is not a closing transition"),
        "мягкий пинг не говорит, что текущий статус не закрывающий: {prompt}"
    );
}

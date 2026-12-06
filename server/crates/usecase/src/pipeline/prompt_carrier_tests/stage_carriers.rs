//! Пины серверных носителей: то, что сервер шлёт сам — маркеры стадий
//! `STAGE_PROMPTS`, контракт спавна и волны аналитика. Потеря маркера,
//! указателя на деф или данных задачи в промпте должна сделать пин
//! красным.

use crate::pipeline::actions::{spawn_prompt, STAGE_PROMPTS};
use crate::pipeline::analyst::analyst_prompt;
use crate::pipeline::analyst_review::analyst_review_prompt;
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
    let prompt = spawn_prompt(&board(), &task, uwuwu_domain::Slot::Design);

    assert!(prompt.contains("#7") && prompt.contains(BOARD) && prompt.contains(PROJECT));
    assert!(prompt.contains("stage=developer/design"));
    assert!(prompt.contains("Methodology: agents/developer.md"));
    assert!(prompt.contains("SLEEPS after the reply"));
    assert!(prompt.contains("uwuwu_person_show") && prompt.contains("uwuwu_docs_read"));
}

#[test]
fn spawn_prompt_lists_project_docs_folder() {
    let task = Task::new(7, "t".into(), Status::Design);
    let prompt = spawn_prompt(&board(), &task, Slot::Design);

    assert!(
        prompt.contains("uwuwu_docs_ls {path: \"Projects/proj-1647\"}"),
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
        let prompt = spawn_prompt(&board(), &task, slot);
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
        let prompt = spawn_prompt(&board(), &task, slot);
        assert!(
            !prompt.contains("task_claim"),
            "{slot:?}: ревью- и тест-слоту заявка дев-слота не нужна — сессию пишет фабрика"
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
    }
}

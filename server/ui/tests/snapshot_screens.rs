//! Матрица снапшотов экранов (#2371, UC-1): карточка, модалка новой
//! задачи, цели, расписание и детальный вид «В работе».
mod common;
use common::{run_snapshot, seed_for_screen, DESKTOP, MOBILE};

#[test]
fn card_desktop_snapshot() {
    run_snapshot(DESKTOP, |app| seed_for_screen(app, "card"), "card-desktop");
}

#[test]
fn card_mobile_snapshot() {
    run_snapshot(MOBILE, |app| seed_for_screen(app, "card"), "card-mobile");
}

#[test]
fn new_task_modal_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| seed_for_screen(app, "new-task"),
        "new-task-modal",
    );
}

#[test]
fn goals_desktop_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| seed_for_screen(app, "goals"),
        "goals-desktop",
    );
}

#[test]
fn schedule_desktop_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| seed_for_screen(app, "schedule"),
        "schedule-desktop",
    );
}

#[test]
fn board_detail_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| seed_for_screen(app, "board-detail"),
        "board-detail",
    );
}

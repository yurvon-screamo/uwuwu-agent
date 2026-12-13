//! Матрица снапшотов экранов (#2371, UC-1; #2391: запись инвентаря —
//! единственный источник имени, размера и сида): карточка, модалка
//! новой задачи, цели, расписание и детальный вид «В работе».
mod common;
use common::run_snapshot_by_id;

#[test]
fn card_desktop_snapshot() {
    run_snapshot_by_id("card-desktop");
}

/// Высокий вьюпорт записи инвентаря: вкладки каналов (#2399)
/// и лента умещаются целиком.
#[test]
fn card_comments_channels_snapshot() {
    run_snapshot_by_id("card-comments");
}

#[test]
fn card_mobile_snapshot() {
    run_snapshot_by_id("card-mobile");
}

#[test]
fn new_task_modal_snapshot() {
    run_snapshot_by_id("new-task-modal");
}

#[test]
fn goals_desktop_snapshot() {
    run_snapshot_by_id("goals-desktop");
}

#[test]
fn schedule_desktop_snapshot() {
    run_snapshot_by_id("schedule-desktop");
}

#[test]
fn board_detail_snapshot() {
    run_snapshot_by_id("board-detail");
}

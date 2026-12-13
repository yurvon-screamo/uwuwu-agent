//! Снапшоты вики-экранов (#2414) отдельным бинарём: основной
//! snapshot_screens на CI (лавapipe) сегрегается при 42 параллельных
//! wgpu-устройствах; десять вики-состояний живут своим процессом.
mod common;
use common::run_snapshot_by_id;

// Вики-экраны (#2414) по инвентарю #2389.
#[test]
fn docs_read_snapshot() {
    run_snapshot_by_id("docs-read");
}
#[test]
fn docs_edit_snapshot() {
    run_snapshot_by_id("docs-edit");
}
#[test]
fn docs_new_snapshot() {
    run_snapshot_by_id("docs-new");
}
#[test]
fn docs_empty_snapshot() {
    run_snapshot_by_id("docs-empty");
}
#[test]
fn docs_error_snapshot() {
    run_snapshot_by_id("docs-error");
}
#[test]
fn docs_mobile_snapshot() {
    run_snapshot_by_id("docs-mobile");
}
#[test]
fn experience_read_snapshot() {
    run_snapshot_by_id("experience-read");
}
#[test]
fn experience_mobile_snapshot() {
    run_snapshot_by_id("experience-mobile");
}
#[test]
fn experience_edit_snapshot() {
    run_snapshot_by_id("experience-edit");
}
#[test]
fn experience_new_snapshot() {
    run_snapshot_by_id("experience-new");
}

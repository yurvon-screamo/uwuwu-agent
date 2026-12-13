//! Снапшоты доски (#1531, матрица #2371; #2391: запись инвентаря —
//! единственный источник имени, размера и сида).
mod common;
use common::run_snapshot_by_id;

#[test]
fn board_empty_state_snapshot() {
    run_snapshot_by_id("board-empty");
}

/// Мобильная ширина (#2368): группы стеком, карточки читаемы.
/// Размер 461x998 — kittest zoom по умолчанию ≠1: логические 390pt
/// на холсте 390px снапшот кропит справа, 461 даёт честную картину.
#[test]
fn board_mobile_snapshot() {
    run_snapshot_by_id("board-mobile");
}

/// Карточка задачи (#2373): итог слева от параметров двумя столбцами,
/// постановка ниже — без дублей и пустоты.
#[test]
fn board_card_snapshot() {
    run_snapshot_by_id("board-card");
}

//! Снапшоты доски (#1531, матрица #2371): десктоп и мобильная ширина.
mod common;
use common::{board_rows, run_snapshot, seed_for_screen, DESKTOP, MOBILE};

#[test]
fn board_empty_state_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| app.debug_seed_board(board_rows()),
        "board-empty",
    );
}

/// Мобильная ширина (#2368): группы стеком, карточки читаемы.
/// Размер 461x998 — kittest zoom по умолчанию ≠1: логические 390pt
/// на холсте 390px снапшот кропит справа, 461 даёт честную картину.
#[test]
fn board_mobile_snapshot() {
    run_snapshot(
        MOBILE,
        |app| seed_for_screen(app, "board-mobile"),
        "board-mobile",
    );
}

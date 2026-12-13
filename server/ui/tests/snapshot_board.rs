//! Снапшоты доски (#1531, матрица #2371): десктоп и мобильная ширина.
mod common;
use common::{board_rows, run_snapshot, seed_for_screen, task_card, task_row, DESKTOP, MOBILE};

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

/// Длинный токен без пробелов в заголовке (#2397-overflow, скрин
/// владельца): рвётся внутри карточки, за рамку не уезжает.
#[test]
fn board_long_token_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            app.debug_seed_board(vec![task_row(
                2399,
                "board/repo_write2w_patch_cells: DIRTY/FOREIGN-остатков-и-мусора",
                "Needs attention",
            )]);
        },
        "board-long-token",
    );
}

/// Карточка задачи (#2373): итог слева от параметров двумя столбцами,
/// постановка ниже — без дублей и пустоты.
#[test]
fn board_card_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.kind = Some("infrastructure".into());
            card.priority = "high".into();
            card.statement = "## Постановка\n\nПолный текст постановки задачи здесь.".into();
            card.result = "Итог коротко: причина найдена, фикс описан.".into();
            app.debug_seed_card(card);
        },
        "board-card",
    );
}

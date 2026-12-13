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

/// Длинный токен без пробелов в заголовке (#2397-overflow, скрин
/// владельца): рвётся внутри карточки, за рамку не уезжает.
#[test]
fn board_long_token_snapshot() {
    run_snapshot_by_id("board-long-token");
}

/// Карточка задачи (#2373): итог слева от параметров двумя столбцами,
/// постановка ниже — без дублей и пустоты.
#[test]
fn board_card_snapshot() {
    run_snapshot_by_id("board-card");
}

/// Точные заголовки со скринов владельца (#2397-overflow-4): длинные
/// токены в узких групповых колонках (~170px при окне 1200) не должны
/// уезжать за рамку карточки.
#[test]
fn board_narrow_long_titles_snapshot() {
    run_snapshot_by_id("board-narrow-long-titles");
}

/// NA без prev_status (#2409, скрин владельца): шапка — одна кнопка
/// «В работу», выбор стадии живёт списком в модалке причины.
#[test]
fn board_card_na_picker_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.prev_status = None;
            app.debug_seed_card(card);
            app.debug_open_reason("status:", 2359, "");
        },
        "card-na-picker",
    );
}

/// Широкий экран (#2400, скрин владельца): контентная колонка растёт
/// с окном, а не островом 1024px по центру пустого пространства.
#[test]
fn board_card_wide_snapshot() {
    run_snapshot_by_id("board-card-wide");
}

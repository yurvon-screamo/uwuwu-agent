//! Снапшоты доски (#1531, матрица #2371; #2391: запись инвентаря —
//! единственный источник имени, размера и сида).
mod common;
use common::run_snapshot_by_id;

#[test]
fn board_empty_state_snapshot() {
    run_snapshot_by_id("board-empty");
}

/// Объёмный прогон (S5 #2508, L3): доска на 300 задач по всем
/// статусам рендерится без паники; снимок объёма не пинится —
/// пиксели скролла презентационного объёма смысла не несут.
#[test]
fn board_volume_300_tasks_renders() {
    let _guard = common::snapshot_serial_lock();
    let mut ui_test = common::UiTest::new(common::DESKTOP);
    common::seed_for_screen(ui_test.harness.state_mut(), "board-volume");
    ui_test.harness.check_accessibility();
    ui_test.harness.run_steps(5);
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

/// Длинный ключ blobs/… после пресайненного URL в Итоге (#2449, скрин
/// владельца #2441): токен пути не уезжает влево за панель.
#[test]
fn board_card_long_key_snapshot() {
    run_snapshot_by_id("card-long-key");
}

/// NA без prev_status (#2409, скрин владельца): шапка — одна кнопка
/// «В работу», выбор стадии живёт списком в модалке причины.
#[test]
fn board_card_na_picker_snapshot() {
    run_snapshot_by_id("card-na-picker");
}

/// Широкий экран (#2400, скрин владельца): контентная колонка растёт
/// с окном, а не островом 1024px по центру пустого пространства.
#[test]
fn board_card_wide_snapshot() {
    run_snapshot_by_id("board-card-wide");
}

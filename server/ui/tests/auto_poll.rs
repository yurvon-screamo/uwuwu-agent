//! Автообновление доски short polling-ом (#2392): просроченный таймер
//! опрашивает текущий список ровно один раз; открытая модалка опрос
//! блокирует до следующего не заблокированного кадра.
mod common;

use common::{board_rows, UiTest, DESKTOP};

fn board_poll(ui: &UiTest) -> usize {
    ui.request_paths()
        .iter()
        .filter(|p| p.contains("/board"))
        .count()
}

#[test]
fn expired_poll_requests_board_once_until_response() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_board(board_rows());
        app.debug_expire_poll();
    });
    ui.settle();
    assert_eq!(board_poll(&ui), 1, "просроченный таймер опросил доску");

    // Ответа нет (мок молчит) — второй опрос в полёте не дублируем.
    ui.clear_requests();
    ui.settle();
    assert_eq!(board_poll(&ui), 0, "дубль в полёте запрещён");
}

#[test]
fn open_modal_blocks_poll() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_board(board_rows());
        app.debug_open_new_task("Черновик");
        app.debug_expire_poll();
    });
    ui.settle();
    assert_eq!(board_poll(&ui), 0, "модалка новой задачи блокирует опрос");
}

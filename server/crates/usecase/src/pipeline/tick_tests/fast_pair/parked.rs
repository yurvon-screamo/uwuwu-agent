//! uwuwu#3468: строка батча в Needs attention блокирует финиш батча.

use super::gate::{batch_row, open_green};
use super::*;
use crate::ports::PrState;

#[tokio::test]
async fn parked_row_blocks_finish_and_daemon_3468() {
    // uwuwu#3468 (origa#1288): строка батча в Needs attention (вопрос
    // владельцу), остальные одобрены. Финиш-промпт не едет и плечо automerge
    // демона PR батча не мержит: правка припаркованной строки не уходит в
    // master без ревью. Ответ владельца возвращает строку — финиш едет.
    let rows = vec![
        batch_row(11, Status::InProgress),
        batch_row(12, Status::InProgress),
    ];
    let ((u, board, sessions, _state, plan), prs) = setup_raw(rows, open_green());
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::UserReview);
    status(&board, 12, Status::NeedsAttention);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        0,
        "строка в Needs attention — финиш не едет"
    );
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "демон PR батча пары не мержит"
    );
    // Ответ владельца: строка вернулась в работу ревью — финиш по-прежнему ждёт.
    status(&board, 12, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        0,
        "строка в Result review — финиш не едет"
    );
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "демон PR батча пары не мержит"
    );
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        1,
        "все строки в Review — финиш-промпт девелоперу"
    );
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "и после финиш-промпта мержит девелопер, не демон"
    );
}

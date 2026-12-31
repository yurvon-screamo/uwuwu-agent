//! Финиш строк со своей веткой и строк в Review без батча (uwuwu#3398,
//! раунд ревью: Common 1 и 2; #3459: после мержа строки остаются в Review
//! владельца, батч закрывается по смёрженному PR или завершённому финишу).

use super::gate::{batch_row, open_green};
use super::*;

#[tokio::test]
async fn own_branch_row_after_approve_gets_finish_and_holds_batch() {
    // строка со своей веткой и PR принята в Result review: после approve она
    // едет в финиш-промпте отдельной группой и держит батч, пока PR не
    // смержен; после финиша строка остаётся в Review владельца (#3459)
    let mut own = fast(11, Status::ReviewResult);
    carrier(&mut own, 77, true);
    own.set_depth(Depth::Fast);
    let rows = vec![own, batch_row(12, Status::InProgress)];
    let (u, board, sessions, state, plan) = setup_raw(rows, open_green()).0;
    u.run(&plan).await.unwrap();
    status(&board, 12, Status::Done);
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::UserReview);
    u.run(&plan).await.unwrap();
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains(crate::FAST_PAIR_FINISH_MARKER),
        "финиш-промпт по строке своей ветки"
    );
    assert!(
        text.split("own PR").nth(2).unwrap().contains("- #11 «t11»"),
        "строка своей ветки названа в группе своих PR"
    );
    assert!(
        batch(&state).is_some(),
        "PR не смёржен — строка ждёт финиша девелопера, батч открыт"
    );
    // девелопер смержил и оставил строку в Review (automerge off, #3459)
    board
        .rows
        .lock()
        .unwrap()
        .iter_mut()
        .find(|t| t.number() == 11)
        .unwrap()
        .set_automerge(false);
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_some(),
        "первый финишный ход ещё не завершён — батч открыт"
    );
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_none(),
        "финиш завершён — батч закрыт без Done"
    );
    let left = board.rows.lock().unwrap();
    let row = left.iter().find(|t| t.number() == 11).unwrap();
    assert_eq!(
        row.status(),
        Status::UserReview,
        "строка осталась в Review владельца (#3459)"
    );
}

#[tokio::test]
async fn review_row_without_batch_enters_batch_and_gets_finish() {
    // батча нет (закрылся до выката или по парковке финиша), строка в Review
    // с ещё не смёрженным PR: она принимается в новый батч, ветку не
    // переписывает, получает финиш-промпт
    let mut stuck = fast(11, Status::UserReview);
    carrier(&mut stuck, 11, true);
    stuck.set_depth(Depth::Fast);
    let (u, board, sessions, state, plan) = setup_raw(vec![stuck], open_green()).0;
    u.run(&plan).await.unwrap();
    let b = batch(&state).expect("строка в Review без батча принята в батч");
    assert_eq!(b.tasks, vec![11]);
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        1,
        "финиш-промпт доставлен"
    );
    assert!(
        !log(&board).iter().any(|l| l.starts_with("branch#")),
        "строке в Review ветку батча не пишут"
    );
    assert!(
        batch(&state).is_some(),
        "PR не смёржен — строка ждёт финиша, батч не закрыт"
    );
}

#[tokio::test]
async fn review_row_with_merged_pr_stays_with_owner_not_in_batch_3459() {
    // #3459: строка в Review со смёрженным PR уже финиширована — пара её
    // не принимает, финиш-промпт не шлёт; строка висит в Review владельца
    let mut done_merged = fast(11, Status::UserReview);
    carrier(&mut done_merged, 11, true);
    done_merged.set_depth(Depth::Fast);
    let (u, board, sessions, state, plan) = setup_pr(vec![done_merged], PrState::Merged);
    u.run(&plan).await.unwrap();
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_none(),
        "строка со смёрженным PR в батч не принята (#3459)"
    );
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        0,
        "финиш-промпт не доставлен"
    );
    let rows = board.rows.lock().unwrap();
    let row = rows.iter().find(|t| t.number() == 11).unwrap();
    assert_eq!(row.status(), Status::UserReview, "строка осталась в Review");
}

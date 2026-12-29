//! uwuwu#3267: директ-строка финиширует в Review из Todo и Analys по
//! пути записи — классы читаются с носителя на этих рёбрах (ревью раунда
//! 1: без пар в `relevant` гейт канона судил ребро с direct = false).

use super::*;

fn direct_fields() -> Arc<FakeFields> {
    let fields = Arc::new(FakeFields::default());
    fields
        .stored
        .lock()
        .expect("fake fields")
        .insert(naming::F_DIRECT.into(), "on".into());
    fields
}

async fn finish(fields: Arc<FakeFields>, from: Status) -> Result<(), String> {
    let (u, board) = writecase(fields);
    board.carrier.lock().expect("fake carrier").status = from;
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            status: Some(Status::UserReview),
            // гард входа в Review (#2352): automerge-строка без PR-ячейки
            // не пускается — здесь проверяется ребро, а не гард
            automerge: Some(false),
            // выход из Analys требует заполненного Priority (гейт #1280)
            priority: Some("low".into()),
            ..Default::default()
        },
    )
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[tokio::test]
async fn direct_row_finishes_in_review_from_todo_and_analys_3267() {
    for from in [Status::Todo, Status::Analys] {
        finish(direct_fields(), from)
            .await
            .unwrap_or_else(|e| panic!("direct-строка из {from:?}: {e}"));
    }
}

#[tokio::test]
async fn plain_row_is_still_refused_review_from_todo_and_analys_3267() {
    for from in [Status::Todo, Status::Analys] {
        let err = finish(Arc::new(FakeFields::default()), from)
            .await
            .expect_err("без флага direct ребро закрыто");
        assert!(
            err.contains("outside the pipeline canon"),
            "{from:?}: {err}"
        );
    }
}

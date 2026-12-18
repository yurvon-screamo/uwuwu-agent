//! Пин тестера #2695: метка канала на re-entry пути тестера — в дельте
//! смешанного хвоста помечается только межпарный Dev-вердикт, тела Test и
//! User идут без меток, Analys отрезан. Рост baseline-файла `reentry.rs`
//! не нужен — сценарий прямой доставки живёт здесь.

use super::delivery_pair::tester_task;
use super::*;

/// #2695 (тестер): re-entry дельта тестера метит каналом только межпарный
/// Dev-коммент (`[channel dev]` вплотную к телу вердикта); тела своей пары
/// (Test) и пользовательского канала (User) — без меток, Analys отрезан.
/// Мутации точки re-entry (`actions.rs:367`): метка каждому телу
/// (`[channel <имя>]`) и жёсткое `[channel dev]` каждому телу — обе дают
/// красный пин (счётчик метки и соседство метки с телом).
#[tokio::test]
async fn reentry_delta_marks_only_dev_verdict_in_mixed_tail() {
    let state = Arc::new(MemState(Mutex::default()));
    let t = tester_task(62, Status::Testing, Slot::Test, "ses_tester_live");
    let mut fake = FakeSessions::new();
    fake.idle_reply = true;
    fake.activity_ms = Some(1000);
    let (u, _board, sessions, _) = fixture_usecase(
        vec![t.clone()],
        vec![
            comment_ref(
                "r-test",
                "",
                crate::ports::CommentChannel::Test,
                5000,
                "дельта тестовой пары",
            ),
            comment_ref(
                "r-dev",
                "",
                crate::ports::CommentChannel::Dev,
                5100,
                "вердикт ревьюера",
            ),
            comment_ref(
                "r-user",
                "",
                crate::ports::CommentChannel::User,
                5200,
                "слово владельца",
            ),
            comment_ref(
                "r-analys",
                "",
                crate::ports::CommentChannel::Analys,
                5300,
                "чужой коммент аналитики",
            ),
        ],
        state,
        Arc::new(FixedClock),
        fake,
    );
    let policy = plan(Mode::Live, 7).policy;

    let act = u
        .deliver_tester_reentry(&board_plan(), &t, "ses_tester_live", 0, policy)
        .await
        .expect("re-entry доставка");

    assert_eq!(
        act,
        crate::pipeline::actions::WakeAct::Woke,
        "re-entry wake доставлен"
    );
    let prompts = sessions.prompts.lock().unwrap();
    let delta = prompts
        .iter()
        .find(|p| p.contains("Repeat testing round"))
        .expect("re-entry промпт");
    assert!(delta.contains("дельта тестовой пары"), "{delta}");
    assert!(delta.contains("слово владельца"), "{delta}");
    assert!(
        delta.contains("[channel dev]\nвердикт ревьюера"),
        "метка канала вплотную к телу вердикта: {delta}"
    );
    assert_eq!(
        delta.matches("[channel dev]").count(),
        1,
        "метка [channel dev] ровно у одного межпарного коммента: {delta}"
    );
    assert!(
        !delta.contains("[channel dev]\nдельта тестовой пары"),
        "своя пара не читается как вердикт ревьюера: {delta}"
    );
    assert!(
        !delta.contains("[channel dev]\nслово владельца"),
        "слово владельца не читается как вердикт ревьюера: {delta}"
    );
    assert!(
        !delta.contains("[channel test]"),
        "свой канал без метки: {delta}"
    );
    assert!(
        !delta.contains("[channel user]"),
        "пользовательский канал без метки: {delta}"
    );
    assert!(
        !delta.contains("чужой коммент аналитики"),
        "канал Analys тестеру по-прежнему отрезан: {delta}"
    );
}

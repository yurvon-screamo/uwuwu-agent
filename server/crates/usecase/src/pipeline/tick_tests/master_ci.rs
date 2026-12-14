//! Watcher красного master (uwuwu#2492 срез 2): тик-тесты с фейками
//! зонда и writer — дедуп, экономия проб, предикат доски.

use super::kit::*;
use super::*;
use crate::pipeline::tick::TickPlan;
use crate::ports::{
    MasterCiHead, MasterCiMark, MasterCiVerdict, MasterCiVerdictMark, TickStateStore,
};
use crate::tasks::write::TaskWriter;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use uwuwu_domain::TaskType;

const SHA1: &str = "abc1234deadbeef";
const SHA2: &str = "def5678cafef00d";

fn red() -> MasterCiVerdict {
    MasterCiVerdict::Red {
        failed_required: vec!["CI".into()],
        run_urls: vec!["https://example/run/1".into()],
    }
}

fn setup(
    rows: Vec<Task>,
    head: MasterCiHead,
    verdict: MasterCiVerdict,
    applies: bool,
) -> (
    TickUseCase,
    Arc<MemState>,
    Arc<FakeMasterCi>,
    Arc<FakeWriter>,
    TickPlan,
) {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut u, _board, _sessions, _prs) =
        usecase_with_state(rows, PrState::Missing, state.clone());
    let probe = Arc::new(FakeMasterCi::new(head, verdict));
    let writer = Arc::new(FakeWriter::new());
    u.master_ci = Some(probe.clone());
    u.writer = Some(writer.clone() as Arc<dyn TaskWriter>);
    let mut plan = plan(Mode::Live, 7);
    plan.boards[0].master_ci_applies = applies;
    (u, state, probe, writer, plan)
}

fn mark(state: &Arc<MemState>) -> Option<MasterCiMark> {
    state.master_ci_mark("B", "a/c")
}

#[tokio::test]
async fn green_no_create_and_no_reprobe_same_sha() {
    let (u, state, probe, writer, plan) = setup(
        vec![],
        MasterCiHead::Sha(SHA1.into()),
        MasterCiVerdict::Green,
        true,
    );
    let out = u.run(&plan).await.expect("тик");
    assert_eq!(out.master_red_flagged, 0);
    assert!(writer.created.lock().unwrap().is_empty());
    assert_eq!(mark(&state).unwrap().verdict, MasterCiVerdictMark::Green);
    u.run(&plan).await.expect("второй тик");
    assert_eq!(
        probe.probe_calls.load(Ordering::SeqCst),
        1,
        "чек-зонд один на sha"
    );
    assert_eq!(
        probe.head_calls.load(Ordering::SeqCst),
        2,
        "голова — на тик"
    );
}

#[tokio::test]
async fn pending_no_create() {
    let (u, state, _probe, writer, plan) = setup(
        vec![],
        MasterCiHead::Sha(SHA1.into()),
        MasterCiVerdict::Pending,
        true,
    );
    u.run(&plan).await.expect("тик");
    assert!(writer.created.lock().unwrap().is_empty());
    assert_eq!(mark(&state).unwrap().verdict, MasterCiVerdictMark::Pending);
}

#[tokio::test]
async fn red_creates_exactly_one_task_with_contract_fields() {
    let (u, state, probe, writer, plan) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    let out = u.run(&plan).await.expect("тик");
    assert_eq!(out.master_red_flagged, 1);
    {
        let created = writer.created.lock().unwrap();
        assert_eq!(created.len(), 1);
        let spec = &created[0];
        assert_eq!(
            spec.title,
            "master красный (a/c): required CI упал на abc1234"
        );
        assert_eq!(spec.kind, Some(TaskType::Bug));
        assert_eq!(spec.priority, "high");
        assert_eq!(spec.complexity, "regular");
        assert!(spec.automerge, "automerge задан явно");
        assert!(spec.statement.contains(SHA1), "тело называет полный sha");
        assert!(
            spec.statement.contains("https://example/run/1"),
            "тело называет URL прогона"
        );
    }
    assert_eq!(mark(&state).unwrap().task, Some(4242));
    // Второй тик на том же sha: ни create, ни повторного зонда чеков.
    u.run(&plan).await.expect("второй тик");
    assert_eq!(writer.created.lock().unwrap().len(), 1);
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(probe.probe_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn red_found_in_snapshot_creates_nothing() {
    let existing = Task::new(
        77,
        "master красный (a/c): required CI упал на abc1234".into(),
        Status::Analys,
    );
    let (u, state, _probe, writer, plan) =
        setup(vec![existing], MasterCiHead::Sha(SHA1.into()), red(), true);
    u.run(&plan).await.expect("тик");
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 0);
    assert_eq!(mark(&state).unwrap().task, Some(77));
}

#[tokio::test]
async fn sha_change_reprobes_and_creates_new_episode() {
    let (u, _state, probe, writer, plan) = setup(
        vec![],
        MasterCiHead::Sha(SHA1.into()),
        MasterCiVerdict::Green,
        true,
    );
    u.run(&plan).await.expect("первый тик");
    *probe.head.lock().unwrap() = Some(MasterCiHead::Sha(SHA2.into()));
    *probe.verdict.lock().unwrap() = Some(red());
    u.run(&plan).await.expect("второй тик");
    assert_eq!(probe.probe_calls.load(Ordering::SeqCst), 2);
    let created = writer.created.lock().unwrap();
    assert_eq!(created.len(), 1);
    assert!(created[0].title.contains("def5678"));
}

#[tokio::test]
async fn deferred_head_and_verdict_are_silent_without_mark() {
    let (u, state, probe, writer, plan) = setup(
        vec![],
        MasterCiHead::Deferred,
        MasterCiVerdict::Deferred,
        true,
    );
    u.run(&plan).await.expect("тик");
    assert!(writer.created.lock().unwrap().is_empty());
    assert!(mark(&state).is_none());
    assert_eq!(probe.probe_calls.load(Ordering::SeqCst), 0);

    let (u2, state2, _p2, writer2, plan2) = setup(
        vec![],
        MasterCiHead::Sha(SHA1.into()),
        MasterCiVerdict::Deferred,
        true,
    );
    u2.run(&plan2).await.expect("тик");
    assert!(writer2.created.lock().unwrap().is_empty());
    assert!(mark(&state2).is_none(), "Deferred не пишет вердикт");
}

#[tokio::test]
async fn observe_and_unflagged_board_do_not_probe() {
    let (u, _s, probe, writer, _plan) = setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    let observe = plan(Mode::Observe, 7);
    let mut observe = observe;
    observe.boards[0].master_ci_applies = true;
    u.run(&observe).await.expect("observe-тик");
    assert_eq!(
        probe.head_calls.load(Ordering::SeqCst),
        0,
        "Observe — ноль квоты"
    );
    assert!(writer.created.lock().unwrap().is_empty());

    let (u2, _s2, probe2, writer2, plan2) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), false);
    u2.run(&plan2).await.expect("тик без флага");
    assert_eq!(
        probe2.head_calls.load(Ordering::SeqCst),
        0,
        "доска без флага — ни проб"
    );
    assert!(writer2.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn uncovered_marks_episode_without_task_and_skips_on_same_sha() {
    let (u, state, probe, writer, plan) = setup(
        vec![],
        MasterCiHead::Sha(SHA1.into()),
        MasterCiVerdict::Uncovered,
        true,
    );
    u.run(&plan).await.expect("тик");
    assert!(writer.created.lock().unwrap().is_empty());
    assert_eq!(
        mark(&state).unwrap().verdict,
        MasterCiVerdictMark::Uncovered
    );
    u.run(&plan).await.expect("второй тик");
    assert_eq!(
        probe.probe_calls.load(Ordering::SeqCst),
        1,
        "Uncovered-событие один раз на sha (пропуск дальше)"
    );
}

#[tokio::test]
async fn title_taken_cold_box_never_retries_create_on_same_sha() {
    let (u, state, probe, writer, plan) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    *writer.create_error.lock().unwrap() = Some(
        "title «master красный (a/c): required CI упал на abc1234» is already taken by issue #9 — duplicates forbidden (the row is outside the snapshot: cold box)".into(),
    );
    u.run(&plan).await.expect("первый тик");
    let m = mark(&state).expect("маркер");
    assert_eq!(m.verdict, MasterCiVerdictMark::Red);
    assert!(m.title_taken);
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 1);
    // Холодный ящик: дубля в снапшоте нет, второй тик не долбит create.
    u.run(&plan).await.expect("второй тик");
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        probe.probe_calls.load(Ordering::SeqCst),
        1,
        "чек-зонд не повторяется"
    );
}

#[tokio::test]
async fn generic_create_error_retries_only_after_reprobe_window() {
    let (u, state, _probe, writer, plan) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    *writer.create_error.lock().unwrap() = Some("board unavailable (мок)".into());
    u.run(&plan).await.expect("первый тик");
    let m = mark(&state).expect("маркер");
    assert_eq!(m.task, None);
    assert!(!m.title_taken);
    // Тот же sha в окне перепроба (FixedClock now=2000, checked=2000): без retry.
    u.run(&plan).await.expect("второй тик");
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn red_without_task_heals_by_snapshot_search_on_next_tick() {
    let (u, state, _probe, writer, plan) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    *writer.create_error.lock().unwrap() = Some("board unavailable (мок)".into());
    u.run(&plan).await.expect("первый тик");
    assert_eq!(mark(&state).unwrap().task, None);
    // Строка появилась на доске между тиками (например, краш-окно create):
    // healing поиском по снапшоту без зонда чеков и без create.
    let (mut u3, _b3, _s3, _p3) = usecase_with_state(
        vec![Task::new(
            88,
            "master красный (a/c): required CI упал на abc1234".into(),
            Status::Analys,
        )],
        PrState::Missing,
        state.clone(),
    );
    let probe3 = Arc::new(FakeMasterCi::new(MasterCiHead::Sha(SHA1.into()), red()));
    let writer3 = Arc::new(FakeWriter::new());
    u3.master_ci = Some(probe3.clone());
    u3.writer = Some(writer3.clone() as Arc<dyn TaskWriter>);
    u3.run(&plan).await.expect("тик healing");
    assert_eq!(mark(&state).unwrap().task, Some(88));
    assert_eq!(
        writer3.attempts.load(Ordering::SeqCst),
        0,
        "healing — без create"
    );
    assert_eq!(
        probe3.probe_calls.load(Ordering::SeqCst),
        0,
        "healing — без зонда чеков"
    );
}

/// Low-1 ревью раунда результата: предикат дубля тайтла пинится на
/// НАСТОЯЩЕМ пути TaskWriteUseCase — перефразировка живого текста
/// ошибки в tasks/write/create.rs краснеет здесь, а не молча
/// деградирует в повторные create раз в окно перепроба.
#[tokio::test]
async fn title_taken_pin_matches_real_create_error() {
    use crate::pipeline::tick::master_ci::is_title_taken;
    let title = "master красный (a/c): required CI упал на abc1234";
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board_with_rows(vec![Task::new(9, title.into(), Status::Analys)]),
        fields: Arc::new(FakeFields),
        boards: vec![("p".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    let err = writer
        .create(
            "p",
            crate::tasks::write::NewTask {
                title: title.into(),
                ..Default::default()
            },
        )
        .await
        .expect_err("дубль тайтла обязан отказать create");
    assert!(
        is_title_taken(&err),
        "пин текста дубля живого create уехал: {err}"
    );
}

/// Low-2 ревью: доска с флагом, но пустым repo, не ходит в сеть.
#[tokio::test]
async fn empty_repo_board_skips_probe_entirely() {
    let (u, _state, probe, writer, mut plan) =
        setup(vec![], MasterCiHead::Sha(SHA1.into()), red(), true);
    plan.boards[0].repo = String::new();
    u.run(&plan).await.expect("тик");
    assert_eq!(probe.head_calls.load(Ordering::SeqCst), 0);
    assert!(writer.created.lock().unwrap().is_empty());
}

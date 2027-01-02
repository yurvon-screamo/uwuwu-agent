//! Мастер-пара fast-строк (uwuwu#3258): приём в батч, одна доставка на
//! пару, ревью после работы, гейт мержа. Фейки — общие для `turns`/`life`.

mod finish_rows;
mod gate;
mod home;
mod late;
mod life;
mod parked;
mod switch;
mod turns;

use super::kit::*;
use super::*;
use crate::pipeline::tick::fast_pair::FastPairPolicy;
use crate::pipeline::tick::TickPlan;
use crate::ports::{AssistantReply, PrState};
use uwuwu_domain::Depth;

pub(super) fn fast(n: u64, status: Status) -> Task {
    let mut t = task(n, status);
    t.set_depth(Depth::Fast);
    t
}

/// Fast-строка с веткой, PR и automerge (глубина ставится после носителя:
/// `apply_fields` пишет глубину носителя).
pub(super) fn fast_with_pr(n: u64, status: Status) -> Task {
    let mut t = task(n, status);
    carrier(&mut t, n, true);
    t.set_depth(Depth::Fast);
    t
}

pub(super) fn setup(
    rows: Vec<Task>,
) -> (
    TickUseCase,
    Arc<FakeBoard>,
    Arc<FakeSessions>,
    Arc<MemState>,
    TickPlan,
) {
    setup_pr(rows, PrState::Missing)
}

/// Сборка с фейком PR-шлюза: тесты гейта мержа читают `merges`/`probes`.
#[allow(clippy::type_complexity)]
pub(super) fn setup_raw(
    rows: Vec<Task>,
    pr: PrState,
) -> (
    (
        TickUseCase,
        Arc<FakeBoard>,
        Arc<FakeSessions>,
        Arc<MemState>,
        TickPlan,
    ),
    Arc<FakePrs>,
) {
    let state = Arc::new(MemState(Mutex::default()));
    let (mut u, board, sessions, prs) = usecase_with_state(rows, pr, state.clone());
    u.fast_pair_policy = Some(FastPairPolicy {
        dev_compact_tokens: 500_000,
        compact_cooldown_ms: 0,
    });
    let mut p = plan(Mode::Live, 7);
    p.boards[0].fast_pair = true;
    idle(&sessions);
    ((u, board, sessions, state, p), prs)
}

pub(super) fn setup_pr(
    rows: Vec<Task>,
    pr: PrState,
) -> (
    TickUseCase,
    Arc<FakeBoard>,
    Arc<FakeSessions>,
    Arc<MemState>,
    TickPlan,
) {
    setup_raw(rows, pr).0
}

/// Все сессии фейка отвечают «ход завершён» (idle).
pub(super) fn idle(sessions: &Arc<FakeSessions>) {
    *sessions.assistant_reply.lock().unwrap() = Some(AssistantReply {
        created_ms: 1000,
        text: String::new(),
        finished: true,
        is_latest: true,
        finish: Some("stop".into()),
        model: None,
        error: None,
    });
}

pub(super) fn status(board: &Arc<FakeBoard>, n: u64, to: Status) {
    if let Some(t) = board
        .rows
        .lock()
        .unwrap()
        .iter_mut()
        .find(|t| t.number() == n)
    {
        t.set_status_from_carrier(to);
    }
}

pub(super) fn log(board: &Arc<FakeBoard>) -> Vec<String> {
    board.log.lock().unwrap().clone()
}

pub(super) fn batch(state: &Arc<MemState>) -> Option<crate::ports_fast_pair::FastBatch> {
    state.fast_pair_batch("p")
}

pub(super) fn pair_prompts(sessions: &Arc<FakeSessions>, marker: &str) -> usize {
    sessions
        .prompts
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.contains(marker))
        .count()
}

#[tokio::test]
async fn intake_opens_batch_sets_branch_and_prompts_dev() {
    let (u, board, sessions, state, plan) = setup(vec![
        fast(12, Status::InProgress),
        fast(11, Status::InProgress),
    ]);
    u.run(&plan).await.unwrap();
    let b = batch(&state).expect("батч открыт");
    assert_eq!(
        b.anchor, 11,
        "anchor — минимальный номер на момент открытия"
    );
    assert_eq!(b.tasks, vec![11, 12]);
    assert!(log(&board).contains(&"branch#11=work/task-11".to_string()));
    assert!(
        log(&board).contains(&"branch#12=work/task-11".to_string()),
        "ветка батча на всех строках"
    );
    assert!(
        !log(&board).iter().any(|l| l.starts_with("session#")),
        "построчный спавн не шёл — ячеек слотов нет"
    );
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        1,
        "одна доставка за тик"
    );
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        2,
        "bootstrap task-env + сессия девелопера"
    );
    assert_eq!(
        state
            .master_binding("developer", "p")
            .map(|b| b.0)
            .as_deref(),
        Some("ses_1")
    );
    assert!(
        sessions.moved.lock().unwrap().is_empty(),
        "сессия девелопера не переезжает в env батча (uwuwu#3425): {}",
        sessions.moved.lock().unwrap().join("; ")
    );
    assert_eq!(
        state
            .master_binding("developer", "p")
            .map(|b| b.2)
            .as_deref(),
        Some(plan.boards[0].checkout.as_str()),
        "привязка девелопера — стабильный каталог проекта"
    );
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains("- #11 «t11»") && text.contains("- #12 «t12»"),
        "рабочий список в промпте"
    );
    // uwuwu#3425: сессия стоит в мастер-чекауте — промпт запрещает менять его
    // и называет scratch в env абсолютным путём.
    assert!(
        text.contains("Never modify the session home") && text.contains("/tmp/env/11/repo/scratch"),
        "запрет мастер-чекаута и scratch в промпте: {text}"
    );
}

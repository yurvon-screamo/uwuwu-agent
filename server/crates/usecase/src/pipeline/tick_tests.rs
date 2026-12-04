//! Юнит-тесты тика на in-memory фейках портов (тест-стратегия L2:
//! юзкейсы — с фейками, без сети/досок).
//!
//! Структура (#1864): `kit` — фейки, `fixtures` — билдеры, остальные
//! модули — сцены по контурам тика. Новые сцены ложатся в модуль своего контура.

use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::analyst::{AnalystBoard, AnalystUseCase};
use crate::pipeline::analyst_review::AnalystReviewUseCase;
use crate::pipeline::dreamer::DreamerUseCase;
use crate::pipeline::tick::{
    BoardPlan, Mode, TickOutcome, TickPlan, TickUseCase, PROBE_DEGRADE_MIN_ROWS,
};
use crate::ports::{
    AgentSessionGateway, Clock, CommentRef, DreamerMark, Liveness, PrState, QuotaProbe,
    SessionSpec, TaskBoardRepo, TickStateStore,
};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uwuwu_domain::AgentSlot;
use uwuwu_domain::{
    Agent, BranchName, PeakWindow, PrUrl, Priority, Slot, SpawnPolicy, Status, Task, TaskFields,
    UtcMinute,
};

mod cup;
mod degraded;
mod fixtures;
mod kit;
mod limit;
mod lost;
mod peak;
mod reentry;
mod rounds;
mod spawn;
mod stall;
mod stall_jobs;
mod wake;

use self::fixtures::*;
use self::kit::*;
pub(crate) use kit::{FixedClock, MemState};

/// Задача In Progress с живой дев-сессией (wake-сценарии #1204).
fn dev_task(n: u64, session: &str) -> Task {
    let mut t = task(n, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// Задача Plan review с живой сессией план-ревьюера (окно вердикта #1533).
fn plan_review_task(n: u64, session: &str) -> Task {
    let mut t = task(n, Status::ReviewPlan);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse(session).unwrap(),
    );
    t.apply_fields(f);
    t
}

/// Гейтвей с N busy-сессиями union-скана — харнес held_cup-пинов
/// сайдкаров (#1313): dreamer/analyst/analyst_review решают по busy.
/// outcome задаёт кандидатность филлеров для дримера (is_fresh_candidate).
pub(crate) fn gateway_with_busy_sessions(
    count: usize,
    outcome: &str,
) -> Arc<dyn AgentSessionGateway> {
    let sessions = FakeSessions::new();
    {
        let mut extra = sessions.extra.lock().unwrap();
        for i in 0..count {
            extra.push(crate::ports::SessionInfo {
                id: format!("ses_busy_{i}"),
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: outcome.to_string(),
                total_tokens: 100,
                busy: true,
            });
        }
    }
    Arc::new(sessions)
}

/// Доска с заданными строками — харнес контроль-ранов волн.
pub(crate) fn board_with_rows(rows: Vec<Task>) -> Arc<dyn TaskBoardRepo> {
    Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(rows),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    })
}

/// Чистый state тика для сайдкар-пинов.
pub(crate) fn empty_tick_state() -> Arc<dyn TickStateStore> {
    Arc::new(MemState(Mutex::default()))
}

/// Юзкейс будильника: настраиваемые комменты, активность и idle-фаза хода
/// (сценарии self-эха #1204).
fn wake_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    activity_ms: Option<u64>,
    idle_reply: bool,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeSessions>, Arc<MemState>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments,
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions {
        switched: Mutex::default(),
        prompts: Mutex::default(),
        spawned: Mutex::default(),
        activity_ms,
        dead_sessions: Mutex::default(),
        list_fails: false,
        idle_reply,
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        prompt_fails: false,
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        specs: Mutex::default(),
        live: Mutex::default(),
        activity_fails_sessions: Mutex::default(),
        liveness_unknown: false,
        unknown_sessions: Mutex::default(),
        usage_fails_sessions: Mutex::default(),
        compact_fails: false,
        compact_mark_probe: None,
        compact_mark_at_post: Mutex::default(),
        aborted: Mutex::default(),
        abort_fails: AtomicBool::new(false),
        switched_models: Mutex::default(),
        wake_events: Mutex::default(),
        switch_model_fails: AtomicBool::new(false),
        switch_model_unchanged: false,
        spawn_probe: AtomicBool::new(true),
        usage: Mutex::default(),

        compacted: Mutex::default(),
        compaction_ms: Mutex::default(),
        compaction_fails: AtomicBool::new(false),
        compaction_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        jobs_calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(FixedClock),
        state: state.clone(),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    (u, sessions, state)
}

fn review_window_comments() -> Vec<CommentRef> {
    // литерал окна «вердикт опубликован → статус переведён» (#1533),
    // общий для обеих фаз репродукции
    vec![
        CommentRef {
            id: "old-seen".into(),
            created_ms: 1000,
            body: "старое".into(),
        },
        CommentRef {
            id: "verdict".into(),
            created_ms: 3000,
            body: "request_changes ревьювера".into(),
        },
    ]
}

/// Честная лента для comment-верификации (#1331): пост попадает в
/// контрольное чтение; прочие носители — пусто.
#[derive(Default)]
struct CommentBoard {
    comments: Mutex<Vec<CommentRef>>,
}

#[async_trait]
impl TaskBoardRepo for CommentBoard {
    async fn read_board(&self, _board: &str) -> UsecaseResult<Vec<Task>> {
        Ok(Vec::new())
    }
    async fn set_status(
        &self,
        _b: &str,
        _n: u64,
        _s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(_s).to_string(),
        })
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _p: Option<&str>,
        _a: Option<bool>,
        _d: Option<bool>,
        _f: Option<bool>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }
    async fn row_status(&self, _b: &str, _n: u64) -> UsecaseResult<Option<Status>> {
        Ok(None)
    }
    // строк задач фейк не несёт — только комментарии (close на нём честно
    // отвечает «не на досках»)
    async fn row_exists(&self, _b: &str, _n: u64) -> UsecaseResult<bool> {
        Ok(false)
    }
    async fn set_session(&self, _b: &str, _n: u64, _slot: Slot, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_branch(&self, _b: &str, _n: u64, _branch: &BranchName) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_pr(&self, _b: &str, _n: u64, _pr_url: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn clear_session(&self, _b: &str, _n: u64, _slot: Slot) -> UsecaseResult<()> {
        Ok(())
    }
    async fn post_comment(&self, _n: u64, body: &str) -> UsecaseResult<String> {
        let mut c = self.comments.lock().unwrap();
        let id = format!("fakec-{}", c.len() + 1);
        c.push(CommentRef {
            id: id.clone(),
            created_ms: 0,
            body: body.to_string(),
        });
        Ok(id)
    }
    async fn close_issue(&self, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, _n: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(self.comments.lock().unwrap().clone())
    }
    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<crate::ports::IssueView> {
        Ok(crate::ports::IssueView {
            task: Task::new(n, String::new(), Status::Empty),
            body: String::new(),
            comments: vec![],
        })
    }
    async fn issue_fields(&self, _n: u64) -> UsecaseResult<TaskFields> {
        Ok(TaskFields::default())
    }
    async fn create_issue(
        &self,
        _b: &str,
        _p: &str,
        _title: &str,
        _body: &str,
        _kind: Option<&str>,
    ) -> UsecaseResult<u64> {
        Ok(1)
    }
    async fn set_issue_type(&self, _n: u64, _kind: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn rename_issue(&self, _n: u64, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn patch_cells(&self, _n: u64, _m: crate::ports::FmMutator) -> UsecaseResult<()> {
        Ok(())
    }
    async fn close_issue_ext(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }
    async fn replace_body(&self, _n: u64, _b: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Срез 4 (#1281): недостоверная проба живости в момент эскалации —
#[tokio::test]
async fn observe_never_touches_ports() {
    let (u, board, sessions, _) = usecase(vec![task(1, Status::InProgress)], PrState::Missing);
    let out = u.run(&plan(Mode::Observe, 7)).await.unwrap();
    assert_eq!(out.spawns_allowed, 1);
    assert_eq!(out.spawns_done, 0);
    assert!(board.log.lock().unwrap().is_empty(), "мутаций доски нет");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавнов нет");
}

/// Фикстура носителя мержа: ветка (+PR) + automerge — для кейсов
/// действия Automerge.
fn carrier(t: &mut Task, n: u64, with_pr: bool) {
    let mut f = TaskFields::default();
    f.set_branch(BranchName::parse(&format!("work/task-{n}")).unwrap());
    if with_pr {
        f.open_pr(PrUrl::parse(&format!("https://github.com/a/c/pull/{n}")).unwrap())
            .unwrap();
    }
    t.apply_fields(f);
    t.set_automerge(true);
}

/// Полоса отказов пробы достигает порога деградации (#1281): пять слепых
#[tokio::test]
async fn automerge_merged_is_noop_row_stays_review() {
    // #1232: PR уже влит (вручную/раньше) — no-op: merge-API не зовётся,
    // Done/close не ставятся, строка ждёт владельца в Review
    // (инцидент #1151/#1162 — ложный bounce смерженной строки недопустим)
    let mut t = task(3, Status::UserReview);
    carrier(&mut t, 3, true);
    let (u, board, _, prs) = usecase(vec![t], PrState::Merged);
    // резолв совпадает с живой ячейкой — переписывания нет (ревью Low #1519)
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/3".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0, "no-op не считается мержем");
    assert_eq!(out.automerge_bounced, 0, "no-op — не bounce");
    assert_eq!(prs.merges.lock().unwrap().len(), 0, "merge-API не зовётся");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().all(|l| !l.contains("pr#3=")),
        "живая ячейка не переписывается: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#3")),
        "статус не трогается: {log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("close#3")));
}

#[tokio::test]
async fn automerge_merged_via_branch_is_noop_and_fills_cell() {
    // #1519, ревью Common: ячейка пуста/протухла, PR смержен руками
    // (веточная проба state=all) — Merged, НЕ Missing-bounce: строка
    // ждёт владельца в Review, canonical ячейка дозаполняется резолвом
    // (шторм-кейс #1424: тики стоят, владелец мержит руками)
    let mut t = task(82, Status::UserReview);
    carrier(&mut t, 82, false);
    let (u, board, _, prs) = usecase(vec![t], PrState::Merged);
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/99".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0);
    assert_eq!(
        out.automerge_bounced, 0,
        "смерженный руками PR — не bounce «PR not found»"
    );
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "merge-API не зовётся"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.contains("pr#82=https://github.com/a/c/pull/99")),
        "ячейка дозаполнена резолвом смерженного PR: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#82")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merged_cell_fill_failure_warns_without_bounce() {
    // #1519, ревью Low раунда 3: отказ записи на Merged — warn без bounce
    // (строка и так ждёт владельца в Review, мержа не будет)
    let mut t = task(85, Status::UserReview);
    carrier(&mut t, 85, false);
    let (u, board, _, prs) = usecase(vec![t], PrState::Merged);
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/99".into());
    board
        .set_pr_fails
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0);
    assert_eq!(
        out.automerge_bounced, 0,
        "отказ записи на Merged — не bounce: строка ждёт владельца"
    );
    assert!(prs.merges.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().all(|l| !l.contains("pr#85=")),
        "ячейка не записана (отказ носителя): {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#85")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_green_open_without_url_bounces_defensively() {
    // #1519, ревью Low (остаток раунда 1): defensive-ветка «зелёный Open
    // без цели» — bounce с честным текстом, счётчик стоит; на текущих
    // гейтвеях недостижима (Open = вердикт о конкретном PR) — фиксация
    // контракта на случай будущего шлюза
    let mut t = task(86, Status::UserReview);
    carrier(&mut t, 86, false);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    // url: None — вердикт Open без конкретного PR
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0);
    assert_eq!(out.automerge_bounced, 1, "без цели вердикта мержа нет");
    assert!(prs.merges.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.contains("comment#86=") && l.contains("probe resolved no PR URL")),
        "bounce-коммент называет настоящую причину: {log:?}"
    );
}

#[tokio::test]
async fn automerge_closed_bounces_with_counter() {
    // #1519, ревью Low: bounce любого типа — счётчик; Closed — семантический
    let mut t = task(83, Status::UserReview);
    carrier(&mut t, 83, true);
    let (u, board, _, _) = usecase(vec![t], PrState::Closed);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 1);
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#83=InProgress")),
        "{log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_failure_bounces_with_counter() {
    // #1519, ревью Low: отказ merge-API — bounce с причиной, счётчик стоит
    let mut t = task(84, Status::UserReview);
    carrier(&mut t, 84, true);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    prs.merge_fails.store(true, Ordering::Relaxed);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0, "неудавшийся мерж не считается");
    assert_eq!(
        out.automerge_bounced, 1,
        "merge fail — семантический bounce"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#84=InProgress")),
        "{log:?}"
    );
}

#[tokio::test]
async fn automerge_red_ci_bounces_to_in_progress() {
    let mut t = task(4, Status::UserReview);
    carrier(&mut t, 4, true);
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: false,
        },
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "bounce — наблюдаемый исход (#1519)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#4=InProgress")),
        "{log:?}"
    );
    assert!(
        log.iter().any(|l| l.contains("comment#4=")),
        "bounce несёт коммент: {log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("close#4")));
}

#[tokio::test]
async fn automerge_green_merges_row_stays_review() {
    // #1232: зелёный мержит, но строка остаётся в Review — Done всегда
    // за владельцем
    let mut t = task(5, Status::UserReview);
    carrier(&mut t, 5, true);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/5".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(prs.merges.lock().unwrap().len(), 1);
    assert_eq!(out.automerge_accepted, 1);
    assert_eq!(out.automerge_bounced, 0, "мерж — не bounce");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().all(|l| !l.contains("pr#5=")),
        "живая ячейка не переписывается (резолв == ячейке): {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#5")),
        "статус не трогается (остаётся Review): {log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("close#5")));
}

#[tokio::test]
async fn automerge_fills_empty_pr_cell_from_probe_before_merge() {
    // #1519 (дефект 2, скорректированная премиса): пустая canonical
    // PR-ячейка + PR найден веточной пробой — демон дозаполняет ячейку
    // резолвом ДО мержа и мержит по probe-верифицированному URL; прежнее
    // поведение — merge("") → bounce «PR-URL не парсится» (мусорный
    // авторемонт с раундтрипом)
    let mut t = task(77, Status::UserReview);
    carrier(&mut t, 77, false);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/77".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 1, "мерж состоялся");
    assert_eq!(out.automerge_bounced, 0, "дозаполнение — не bounce");
    assert_eq!(
        prs.merges.lock().unwrap().as_slice(),
        ["https://github.com/a/c/pull/77"],
        "мерж по probe-верифицированному URL, не по пустой ячейке"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.contains("pr#77=https://github.com/a/c/pull/77")),
        "canonical ячейка дозаполнена резолвом: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#77")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_repairs_stale_pr_cell_from_probe() {
    // #1519: протухшая ячейка (URL не резолвится) + живой PR по ветке —
    // ячейка отремонтирована резолвом, мерж по нему же
    let mut t = task(78, Status::UserReview);
    carrier(&mut t, 78, true); // ячейка: https://github.com/a/c/pull/78
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/99".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 1);
    assert_eq!(
        prs.merges.lock().unwrap().as_slice(),
        ["https://github.com/a/c/pull/99"],
        "мерж по резолву, не по протухшей ячейке"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.contains("pr#78=https://github.com/a/c/pull/99")),
        "протухшая ячейка отремонтирована: {log:?}"
    );
}

#[tokio::test]
async fn automerge_cell_fill_failure_bounces_without_merge() {
    // #1519: отказ записи ячейки — bounce (канон UC-01), мержа нет.
    // Пин порядка «дозаполнение ДО мержа» (ревью Low #1519): merge
    // структурно стоит за fill-блоком одной линейной функции — отказ
    // fill делает merge недостижимым; «fill после merge» исключён
    // `?`-секвенированием, не только тестом.
    let mut t = task(79, Status::UserReview);
    carrier(&mut t, 79, false);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/79".into());
    board
        .set_pr_fails
        .store(true, std::sync::atomic::Ordering::Relaxed); // мок-отказ записи canonical PR-ячейки
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0, "мержа без ячейки нет");
    assert_eq!(out.automerge_bounced, 1, "отказ дозаполнения — bounce");
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "merge-API не зовётся"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#79=InProgress")),
        "bounce в In Progress: {log:?}"
    );
}

#[tokio::test]
async fn automerge_conflict_bounces_to_in_progress() {
    let mut t = task(8, Status::UserReview);
    carrier(&mut t, 8, true);
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Open {
            mergeable: false,
            ci_green: true,
        },
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "bounce — наблюдаемый исход (#1519)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#8=InProgress")),
        "{log:?}"
    );
}

#[tokio::test]
async fn automerge_missing_pr_with_branch_bounces() {
    let mut t = task(6, Status::UserReview);
    carrier(&mut t, 6, false);
    let (u, board, _, _) = usecase(vec![t], PrState::Missing);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "bounce — наблюдаемый исход (#1519)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#6=InProgress")),
        "{log:?}"
    );
}

#[tokio::test]
async fn automerge_pending_is_quiet() {
    // mergeable считается / чеки бегут — вердикт следующего тика,
    // строку не трогаем (#1232: ложный конфликт/green недопустим)
    let mut t = task(9, Status::UserReview);
    carrier(&mut t, 9, true);
    let (u, board, _, _) = usecase(vec![t], PrState::Pending);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#9") || l.contains("comment#9")),
        "pending тих: {log:?}"
    );
}

#[tokio::test]
async fn automerge_foreign_url_is_quiet_row_stays_review() {
    // #1269: PR-URL неуправляемого вендора (GHE-форма на чужом хосте,
    // Gitea без токена, API-отказ инстанса) — Foreign: PR есть, bounce
    // «PR не найден» ложен; строка ждёт владельца в Review
    let mut t = task(11, Status::UserReview);
    carrier(&mut t, 11, true);
    let (u, board, _, prs) = usecase(vec![t], PrState::Foreign);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(prs.merges.lock().unwrap().len(), 0, "merge не зовётся");
    assert_eq!(out.automerge_accepted, 0);
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#11") || l.contains("comment#11")),
        "foreign тих: строка ждёт владельца — {log:?}"
    );
}

#[tokio::test]
async fn automerge_docs_only_is_not_probed() {
    // docs-only (нет PR и ветки) — домен не решает Automerge: тик не
    // прощупывает PR, строка ждёт владельца в Review (#1232)
    let mut t = task(7, Status::UserReview);
    t.set_automerge(true);
    let (u, board, _, prs) = usecase(vec![t], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(prs.merges.lock().unwrap().len(), 0);
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#7") || l.contains("comment#7")),
        "docs-only строка не трогается: {log:?}"
    );
}

#[tokio::test]
async fn branchless_pr_cell_is_not_probed_and_waits_for_owner() {
    // #1155 + #1232: безветочная ячейка (Artifact) — мержить нечего, тик
    // строку не прощупывает (никаких probe/bounce/Done) — она ждёт владельца
    // в Review; URL при этом виден на карточке (fm, см. e2e tools_tests).
    // До #1232 исходом был Done «без PR» — класс ложного Done закрыт гейтом.
    let mut t = task(8, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_artifact(PrUrl::parse("https://github.com/a/c/pull/9").unwrap());
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(vec![t], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty(),
        "нечего мержить — probe не зовётся"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#8")),
        "строка ждёт владельца — статус не меняется"
    );
    assert!(!log.iter().any(|l| l.contains("close#8")));
}

#[tokio::test]
async fn branchless_real_pull_url_also_waits_for_owner() {
    // #1155 (пин 52fda41, семантика #1232): даже РЕАЛЬНЫЙ github pull-URL
    // на безветочной строке не мерж-гейт — ветки нет, кодовый цикл не начат;
    // строка ждёт владельца (PR виден на карточке — fm рендерит Artifact),
    // данные чинятся у источника (#1166 — фабрика пишет Branch при спавне)
    let mut t = task(9, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_artifact(PrUrl::parse("https://github.com/a/c/pull/9").unwrap());
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
        },
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty() && prs.merges.lock().unwrap().is_empty(),
        "без ветки кодового цикла нет — probe/merge не зовутся"
    );
    let log = board.log.lock().unwrap();
    assert!(!log.iter().any(|l| l.contains("status#9")));
    assert!(!log.iter().any(|l| l.contains("close#9")));
}

#[tokio::test]
async fn artifact_url_with_branch_waits_for_owner() {
    // #1286: docs-only с фабричной веткой и артефакт-URL (wiki — инстанс
    // #1159) в PR-ячейке — гейт не пускает строку в automerge-пробу:
    // probe не зовётся, bounce «ветка есть, PR не найден» не случается,
    // строка ждёт владельца в Review. Интеграционный провод доменного
    // гейта (decide → Observe) до мок-hubа: на master тест был красным
    // (Automerge → probe → bounce).
    let mut t = task(21, Status::UserReview);
    t.set_automerge(true);
    let mut f = TaskFields::default();
    f.set_branch(BranchName::parse("work/task-1159").unwrap());
    f.open_pr(PrUrl::parse("https://github.com/a/c/wiki/Runbook").unwrap())
        .unwrap();
    t.apply_fields(f);
    let (u, board, _, prs) = usecase(vec![t], PrState::Missing);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        prs.probes.lock().unwrap().is_empty(),
        "URL не PR-формы — проба не зовётся вовсе"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#21") || l.contains("comment#21")),
        "docs-only с веткой не бончится: {log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("close#21")));
}

#[tokio::test]
async fn observe_does_not_charge_spawn_loops() {
    // Инцидент #1046 (15.11): observe-тики заряжали счётчик спавн-петли
    // (set_spawn_loop звался до Live-гейта) — live эскалировал строку
    // в Needs attention первым же спавном.
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, _, _) = usecase_with_state(
        vec![task(11, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out = u.run(&plan(Mode::Observe, 7)).await.unwrap();
    assert_eq!(out.spawns_allowed, 1, "решение логируется");
    assert!(
        state.0.lock().unwrap().loops.is_empty(),
        "observe не пишет счётчики петель"
    );
}

#[tokio::test]
async fn status_journey_resets_loop_counter() {
    // Счётчик (In Progress, 2) пережил путь IP→Design→Ревью плана→IP:
    // без сброса при наблюдении строки в другом статусе первый же
    // спавн после возврата эскалирует (инцидент #1046).
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .loops
        .push((12, Slot::Dev, Status::InProgress, 2));
    // тик, пока строка в Design: счётчик dev-слота устарел — сброс
    let (u, _, _, _) = usecase_with_state(
        vec![task(12, Status::Design)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        !state
            .0
            .lock()
            .unwrap()
            .loops
            .iter()
            .any(|(n, slot, _, _)| *n == 12 && *slot == Slot::Dev),
        "счётчик dev-слота чужого статуса сброшен"
    );
    // возврат в In Progress: спавн чистый, без эскалации
    let (u2, board, _, _) = usecase_with_state(
        vec![task(12, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "спавн прошёл");
    assert_eq!(out.attention_flagged, 0, "эскалации нет");
    assert!(board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("session#12=")));
}

/// Фейк пробы квоты (#1477): состояние переключается тестом — Exhausted /
/// Ok / Err (сцена спада окна = самовозобновление); счётчик вызовов
/// пинит «проба — только на сталл-решении».
struct FakeQuota {
    state: std::sync::Mutex<FakeQuotaState>,
    calls: std::sync::atomic::AtomicUsize,
}
#[derive(Clone, Copy)]
enum FakeQuotaState {
    Exhausted,
    Ok,
    Err,
}
impl FakeQuota {
    fn new(state: FakeQuotaState) -> Self {
        Self {
            state: std::sync::Mutex::new(state),
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}
#[async_trait::async_trait]
impl QuotaProbe for FakeQuota {
    async fn probe(&self) -> UsecaseResult<crate::ports::QuotaSnapshot> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match *self.state.lock().unwrap() {
            FakeQuotaState::Exhausted => Ok(crate::ports::QuotaSnapshot {
                exhausted: true,
                window_pct: Some(100),
                reset_at_ms: None,
            }),
            FakeQuotaState::Ok => Ok(crate::ports::QuotaSnapshot {
                exhausted: false,
                window_pct: Some(53),
                reset_at_ms: None,
            }),
            FakeQuotaState::Err => Err(UsecaseError::Session("quota probe (мок)".into())),
        }
    }
}

/// Сталл-сцена с пробой квоты: In Progress-строка с дев-сессией в глубокой
/// тишине и раундом пингов, заработанным текущим процессом.
fn quota_stall_usecase(
    board: Arc<FakeBoard>,
    sess: Arc<FakeSessions>,
    state: Arc<MemState>,
    quota: Option<Arc<dyn QuotaProbe>>,
) -> TickUseCase {
    const NOW: u64 = 100_000_000;
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
    }
    TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sess)),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            url: Mutex::default(),
            probes: Mutex::default(),
        }),
        clock: Arc::new(BigClock),
        state,
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: NOW - 50 * 60_000,
        quota,
    }
}

fn quota_stall_fixture(
    quota: Option<Arc<dyn QuotaProbe>>,
) -> (Arc<FakeBoard>, Arc<MemState>, TickUseCase) {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    });
    // раунд пингов текущего процесса: сталл-точка достигнута
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board.clone(), sess, state.clone(), quota);
    (board, state, u)
}

/// Компакция-сталл-сцена: строка в глубокой тишине с раундом пингов,
/// свежайшая запись журнала сессии — running-компакция (нативный
/// compact в полёте, инцидент вечера 30.11). `compaction_ms` — маркер
/// (None — маркера нет), `quota` — проба лимитного гейта.
fn compaction_stall_fixture(
    compaction_ms: Option<u64>,
    quota: Option<Arc<dyn QuotaProbe>>,
) -> (
    Arc<FakeBoard>,
    Arc<MemState>,
    Arc<FakeSessions>,
    TickUseCase,
) {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        compaction_ms: Mutex::new(compaction_ms),
        ..FakeSessions::new()
    });
    // раунд пингов текущего процесса: сталл-точка достигнута
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board.clone(), sessions.clone(), state.clone(), quota);
    (board, state, sessions, u)
}

/// Главный сценарий #1857: тишина при живой сессии — незавершённая
/// компакция. Сталл-механика не применяется: ни пингов, ни эскалации,
/// ни парковки; раунд не пишется; сигнал — счётчик гейта. Красный до
/// фикса: строка паркуется в Needs attention по мёртвому шаблону.
#[tokio::test]
async fn compaction_running_silence_holds_row_without_pings_or_parking() {
    const NOW: u64 = 100_000_000;
    let (board, state, _sessions, u) = compaction_stall_fixture(Some(NOW - 25 * 60_000), None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "компакция-тишина видима в счётчике гейта"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации по компакции нет");
    assert_eq!(out.stall_pings, 0, "автопинг на компакции не отправляется");
    assert_eq!(
        out.soft_pings, 0,
        "мягкий пинг на компакции не отправляется"
    );
    assert_eq!(
        state.0.lock().unwrap().stalls.len(),
        2,
        "каунтеры раунда не растут — компакция не сталл-раунд"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется: компакция — не мёртвый сталл"
    );
    assert!(
        board.comments.is_empty(),
        "коммент-пингов нет — владелец не будится"
    );
}

/// Компакция-гейт старше лимитного (#1857): сцена с исчерпанным окном
/// квоты И маркером компакции — сигнал компакции, лимитная пауза не
/// срабатывает и проба квоты не тратится (причина тишины сессии
/// точнее провайдерного окна). После завершения компакции строку
/// возьмёт лимитный гейт следующим тиком.
#[tokio::test]
async fn compaction_gate_precedes_limit_gate() {
    const NOW: u64 = 100_000_000;
    let quota = Arc::new(FakeQuota::new(FakeQuotaState::Exhausted));
    let (_board, _state, _sessions, u) =
        compaction_stall_fixture(Some(NOW - 25 * 60_000), Some(quota.clone()));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "компакция-тишина классифицирована компакцией"
    );
    assert_eq!(out.limit_paused, 0, "лимитная пауза не сработала");
    assert_eq!(
        quota.calls.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "гейт до квоты: проба квоты на компакции не тратится"
    );
}

/// Err пробы маркера — сталл-проход строки откладывается громко
/// (срез честности #1281): вердикт тишины без маркера недостоверен,
/// эскалация по нему — та же ложная парковка, против которой гейт.
#[tokio::test]
async fn compaction_probe_err_defers_row_pass() {
    let (board, state, sessions, _u) = compaction_stall_fixture(None, None);
    sessions.compaction_fails.store(true, Ordering::SeqCst);
    let u = quota_stall_usecase(board.clone(), sessions, state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.probe_failed, 1,
        "Err пробы маркера — проход отложен громко"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации по недостоверной пробе нет");
    assert_eq!(out.compaction_running, 0, "сигнал компакции не выдаётся");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("status#64=NeedsAttention")),
        "строка не паркуется по недостоверной пробе"
    );
}

/// Проба маркера компакции живёт только на сталл-решении (#1857,
/// ревью Common-1): строка в свежей тишине (ниже мягкого гейта) не
/// доходит до сталл-прохода — маркер в хвосте пробу не дёргает.
/// Гейт, поднятый выше порогов тишины, красит тестом: лишний
/// HTTP-зов на каждую строку каждый тик и сигнал на здоровых
/// компакциях (прецедент limit_probe_runs_only_at_stall_decision).
#[tokio::test]
async fn compaction_probe_skipped_while_silence_below_gate() {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        // тишина 5 минут — ниже мягкого гейта тишины
        activity_ms: Some(NOW - 5 * 60_000),
        idle_reply: true,
        // маркер стоит: лишний вызов пробы виден даже на свежей строке
        compaction_ms: Mutex::new(Some(NOW - 5 * 60_000)),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(
        board,
        sess.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.compaction_calls.load(Ordering::SeqCst),
        0,
        "свежая строка не доходит до сталл-решения — проба маркера не зовётся"
    );
    assert_eq!(
        out.compaction_running, 0,
        "сигнала компакции на свежей строке нет"
    );
}

/// Вторая граница того же контракта (ревью Common-1, фаза 2): тишина
/// глубокая — сталл-проход достигнут, но интервал раунда пингов не
/// вышел, проход завершается до гейта и проба не зовётся. Пин
/// сюрприза ручного прогона #1857: после мягкого пинга сигнал
/// компакции молчит до конца интервала — дизайн из тела, теперь
/// закреплён юнитом.
#[tokio::test]
async fn compaction_probe_skipped_within_round_interval() {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        // тишина 25 минут — мягкий гейт пройден, сталл-проход идёт
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        compaction_ms: Mutex::new(Some(NOW - 25 * 60_000)),
        ..FakeSessions::new()
    });
    // пинг раунда 2 минуты назад — интервал (30 мин) не вышел
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![(64, Status::InProgress, NOW - 2 * 60_000)],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board, sess.clone(), state, None);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        sess.compaction_calls.load(Ordering::SeqCst),
        0,
        "интервал раунда не вышел — проход завершается до гейта"
    );
    assert_eq!(
        out.compaction_running, 0,
        "сигнала компакции внутри интервала нет"
    );
}

/// Фикстура сталл-точки с пробой живых джобов (#1823): тишина 25 мин
/// при завершённом ходе (idle), раунд пингов текущего процесса исчерпан
/// (2 пинга) — без гейта строка эскалируется. job_age — возраст
/// старейшего running-джоба (None — джобов нет), jobs_err — точечный
/// Err пробы (деградация к прежней механике).
fn jobs_stall_fixture(
    job_age: Option<u64>,
    jobs_err: bool,
) -> (Arc<FakeBoard>, Arc<MemState>, TickUseCase) {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let mut err_sessions = Vec::new();
    if jobs_err {
        err_sessions.push("ses_dev_64".to_string());
    }
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        background_busy_age: job_age,
        jobs_err_sessions: Mutex::new(err_sessions),
        ..FakeSessions::new()
    });
    let state = Arc::new(MemState(Mutex::new(MemStateInner {
        stalls: vec![
            (64, Status::InProgress, NOW - 40 * 60_000),
            (64, Status::InProgress, NOW - 35 * 60_000),
        ],
        ..Default::default()
    })));
    let u = quota_stall_usecase(board.clone(), sess, state.clone(), None);
    (board, state, u)
}

/// открыт И молодой джоб стоит — выигрывает компакция-гейт (он раньше),
/// проба джобов не зовётся. Комбинация доказана тестом, а не порядком
/// строк в коде.
#[tokio::test]
async fn compaction_gate_wins_over_live_job() {
    const NOW: u64 = 100_000_000;
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(64, "ses_dev_64")]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sess = Arc::new(FakeSessions {
        activity_ms: Some(NOW - 25 * 60_000),
        idle_reply: true,
        // маркер компакции открыт + молодой джоб — оба супрессора
        compaction_ms: Mutex::new(Some(NOW - 10 * 60_000)),
        background_busy_age: Some(20 * 60_000),
        ..FakeSessions::new()
    });
    let u = quota_stall_usecase(
        board,
        sess.clone(),
        Arc::new(MemState(Mutex::default())),
        None,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.compaction_running, 1,
        "маркер компакции — сигнал компакции"
    );
    assert_eq!(
        out.live_job_suppressed, 0,
        "гейт джобов не достигнут — двойного подавления нет"
    );
    assert_eq!(
        sess.jobs_calls.load(Ordering::SeqCst),
        0,
        "проба джобов за гейтом компакции не зовётся"
    );
    assert_eq!(out.stall_flagged, 0, "эскалации нет");
    assert_eq!(out.stall_pings, 0, "коммент-пинга нет");
    assert_eq!(out.soft_pings, 0, "мягкого пинга нет");
}

fn analyst_board() -> AnalystBoard {
    AnalystBoard {
        project: "p".into(),
        board: "B".into(),
        checkout: "/tmp/checkout".into(),
    }
}

fn analyst_uc(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
) -> (AnalystUseCase, Arc<FakeBoard>) {
    analyst_uc_with_cup(rows, state, sessions, 7)
}

fn review_uc(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
) -> (AnalystReviewUseCase, Arc<FakeBoard>) {
    review_uc_with_cup(rows, state, sessions, 7)
}

#[tokio::test]
async fn analyst_multiboard_no_oversell_within_tick() {
    // #1244-класс (ревью #1231, раунд 2): снимок CUP один, спавны волн
    // тика занимают слоты — при busy == cap−1 волна второй доски
    // откладывается, а не спавнится поверх (оверселл cap+N−1).
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![
            titled(400, "заявка 1", Status::Analys),
            titled(401, "заявка 2", Status::Analys),
        ]),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "p".into(),
                board: "B1".into(),
                checkout: "/checkout-1".into(),
            },
            AnalystBoard {
                project: "p".into(),
                board: "B2".into(),
                checkout: "/checkout-2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 2,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "вторая волна отложена занятым слотом");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 1, "спавн только первой доски");
    assert_eq!(specs[0].directory, "/checkout-1");
}

fn analyst_uc_with_cup(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
    cup: usize,
) -> (AnalystUseCase, Arc<FakeBoard>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    (u, board.clone())
}
fn review_uc_with_cup(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
    cup: usize,
) -> (AnalystReviewUseCase, Arc<FakeBoard>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let u = AnalystReviewUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup,
        compact: None,
    };
    (u, board.clone())
}

/// Прогон тика аналитики с предзаряженным стейтом: возвращает стейт
/// после тика (сценарии сброса/чистки гвардов).
async fn analyst_tick_precharged(inner: MemStateInner, rows: Vec<Task>) -> Arc<MemState> {
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(rows, state.clone(), sessions);
    u.tick().await.unwrap();
    state
}

fn titled(n: u64, title: &str, status: Status) -> Task {
    Task::new(n, title.into(), status)
}

fn fake_session(
    id: &str,
    agent: &str,
    outcome: &str,
    tokens: u64,
    busy: bool,
) -> crate::ports::SessionInfo {
    crate::ports::SessionInfo {
        id: id.into(),
        title: String::new(),
        agent: agent.into(),
        directory: String::new(),
        updated_ms: 0,
        outcome: outcome.into(),
        total_tokens: tokens,
        busy,
    }
}

#[tokio::test]
async fn analyst_wave_held_when_cup_full() {
    // Единый кап (#1231): волна аналитики — такой же запуск хода, как
    // спавн стадии. При полном капе волна откладывается; гарды и
    // кулдауны строк не заряжаются (отложка — не спавн).
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let (u, board) = analyst_uc_with_cup(
        vec![titled(300, "заявка на разбор", Status::Analys)],
        state.clone(),
        sessions.clone(),
        1,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "волна при полном капе не спавнится");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавна нет");
    assert!(
        state.0.lock().unwrap().analys_ms.is_empty(),
        "кулдауны строк не заряжаются отложкой"
    );
    assert!(
        state.0.lock().unwrap().analys_loops.is_empty(),
        "цикл-гвард не заряжается отложкой"
    );
    assert!(board.log.lock().unwrap().is_empty(), "статусы не тронуты");
}

#[tokio::test]
async fn analyst_alive_guard_sees_second_turn() {
    // Регресс #1231: outcome — атрибут последнего финала, при новом ходе
    // не очищается. Аналитик на 2+ ходе (wakeup, busy=true, финал уже
    // был) старым outcome-гвардом не замечался → дубль-волна поверх
    // живого аналитика.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_analyst",
        "analyst",
        "succeeded",
        71_000,
        true,
    ));
    let (u, _) = analyst_uc_with_cup(
        vec![titled(301, "заявка на разбор", Status::Analys)],
        state,
        sessions.clone(),
        7,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "живой аналитик (2+ ход) блокирует волну");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_review_held_when_cup_full() {
    // Ревью-волна аналитики подчинена единому капу, как спавн стадии.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let (u, _) = review_uc_with_cup(
        vec![titled(302, "проработанная заявка", Status::ReviewAnalys)],
        state,
        sessions.clone(),
        1,
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "ревью-волна при полном капе не спавнится");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_held_when_cup_full() {
    // Дример-спавн — тоже запуск хода: при полном капе откладывается.
    struct BigClock;
    impl Clock for BigClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            100_000_000
        }
    }
    let sessions = Arc::new(FakeSessions::new());
    // готовая цель дримера (финал, токены, idle > 30 мин) + чужой ход
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_target",
        "developer",
        "succeeded",
        500,
        false,
    ));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: 100_000_000 - 31 * 60_000,
            ..fake_session("ses_stage", "developer", "", 0, true)
        });
    let u = DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(MemState(Mutex::default())),
        clock: Arc::new(BigClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        checkout: "/tmp/checkout".into(),
        cup: 1,
    };
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "дример-спавн при полном капе отложен");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_revival_of_dreamed_session_reprompts() {
    // #1306: отдрименная сессия получила новые сообщения (revival → финал
    // хода → idle ≥ 30 мин) — дример обязан дообработать дополнение
    // повторным прогоном (ADR-005: инвариант 1:1, wakeup-модель).
    let state = Arc::new(MemState(Mutex::default()));
    // Дрим в T1; revival — активность T2 > T1 (дополнение после дрима).
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_target", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(state, sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "revival отдрименной сессии — повторный прогон");
}

// ---- revival/wakeup контур (#1306, инвариант 1:1 — ADR-005) ----

/// ms «сейчас» дример-сценариев (локальный FixedClock-эквивалент).
const DREAM_NOW: u64 = 100_000_000;

/// DreamerUseCase с локальными часами (now = DREAM_NOW) и канон-моделями.
fn dreamer_uc(state: Arc<MemState>, sessions: Arc<FakeSessions>, cup: usize) -> DreamerUseCase {
    struct DreamClock;
    impl Clock for DreamClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            DREAM_NOW
        }
    }
    DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(DreamClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        checkout: "/tmp/checkout".into(),
        cup,
    }
}

/// Кандидат-источник: дримлен в T1, дополнен в T2 > T1, idle ≥ 30 мин.
fn revived_target() -> crate::ports::SessionInfo {
    crate::ports::SessionInfo {
        updated_ms: DREAM_NOW - 31 * 60_000,
        ..fake_session("ses_target", "developer", "succeeded", 700, false)
    }
}

#[tokio::test]
async fn dreamer_repeat_wakes_linked_session_without_new_spawn() {
    // ADR-005 1:1: revival отдрименной сессии — wakeup ТОЙ ЖЕ дример-сессии
    // («повторный прогон»), нового спавна нет; watermark продвигается.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    // живой носитель из реестра линков (дример-агент — вне кандидатов)
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одно дрим-действие за тик");
    assert!(
        prompts[0].starts_with("ses_dream|"),
        "промпт в связанную дример-сессию"
    );
    assert!(
        prompts[0].contains("Repeat run"),
        "wakeup-промпт повторного прогона"
    );
    assert!(
        prompts[0].contains("ses_target"),
        "промпт называет источник"
    );
    drop(prompts);
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "нового спавна нет — инвариант 1:1"
    );
    assert_eq!(
        state.dreamer_mark("ses_target"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "watermark продвинут на позицию revival'а"
    );
}

#[tokio::test]
async fn dreamer_without_revival_stays_silent() {
    // Контроль зелёного фона: дрим без последующей активности — тишина.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 31 * 60_000));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0, "без revival дример молчит");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_forever_mark_skips_even_after_activity() {
    // Боты (Forever) — не источники опыта: активность их не реанимирует.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::Forever);
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_first_run_links_created_session() {
    // Первый прогон: спавн + связка «исходная → её дример-сессия».
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    let u = dreamer_uc(state.clone(), sessions.clone(), 7);
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1);
    let created = sessions.spawned.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert_eq!(
        state.dreamer_session("ses_target"),
        Some(created[0].clone()),
        "первый прогон связывает носителя с источником"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Post-processing"),
        "новый носитель получает полный промпт пост-обработки"
    );
}

#[tokio::test]
async fn dreamer_repeat_run_counts_into_day_cap() {
    // Повторный прогон — такой же запуск хода: дневной кап его считает.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let day = crate::pipeline::dreamer::jst_day_key(DREAM_NOW);
    for _ in 0..24 {
        state.mark_dreamer_spawn(&day);
    }
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "исчерпанный дневной кап держит и повторный прогон"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_busy_dreamer_blocks_repeat_wakeup() {
    // Живой дример (ход в полёте) блокирует и wakeup-путь — ≤1 живого.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_target", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_target", "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(revived_target());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        true,
    ));
    let u = dreamer_uc(state, sessions.clone(), 7);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "живой дример — спавна и wakeup нет"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dreamer_prune_drops_dead_session_state() {
    // Гигиена: метки/линки сессий вне живого скана сносятся — рост state
    // ограничен живыми сессиями (500-граница легаси ушла, #1306).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_dreamer("ses_live", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.mark_dreamer("ses_dead", DreamerMark::UpTo(DREAM_NOW - 40 * 60_000));
    state.link_dreamer_session("ses_live", "ses_l1");
    state.link_dreamer_session("ses_dead", "ses_d1");
    let sessions = Arc::new(FakeSessions::new());
    // живая сессия — сама в скане (кандидат); ses_target/ses_dead вне него
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            updated_ms: DREAM_NOW - 31 * 60_000,
            ..fake_session("ses_live", "developer", "succeeded", 700, false)
        });
    let u = dreamer_uc(state.clone(), sessions, 7);
    assert_eq!(u.tick().await.unwrap(), 1);
    assert!(
        state.dreamer_mark("ses_dead").is_none(),
        "метка мёртвой сессии снесена"
    );
    assert!(
        state.dreamer_session("ses_dead").is_none(),
        "линк мёртвой сессии снесён"
    );
    assert_eq!(
        state.dreamer_mark("ses_live"),
        Some(DreamerMark::UpTo(DREAM_NOW - 31 * 60_000)),
        "живая сессия обработана штатно"
    );
}

#[tokio::test]
async fn analyst_wave_one_session_for_all_rows() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, board) = analyst_uc(
        vec![
            titled(1, "первая", Status::Analys),
            titled(2, "вторая", Status::Analys),
            titled(3, "уже в пайпе", Status::Todo),
        ],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "N строк Analys → одна сессия волны");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    let specs = sessions.specs.lock().unwrap();
    assert!(matches!(specs[0].agent, AgentSlot::Role(Agent::Analyst)));
    assert_eq!(
        specs[0].directory, "/tmp/checkout",
        "мастер-чекаут, без env"
    );
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "модель аналитика — карта сервера (#1154)"
    );
    assert_eq!(
        specs[0].variant.as_deref(),
        Some(variant_of(&common_raw()).as_str())
    );
    // Todo-строка мимо волны; обе Analys-строки в пачке, счётчик первой попытки
    let inner = state.0.lock().unwrap();
    assert_eq!(inner.analys_loops.len(), 2, "только строки волны");
    for (n, st, r) in &inner.analys_loops {
        assert_eq!(*st, Status::Analys);
        assert_eq!(*r, 0, "строка #{n}: захват без круга (#1241)");
    }
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#")),
        "волна не двигает статусы сама"
    );
}

#[tokio::test]
async fn analyst_wave_reuses_live_master_session_1607() {
    // Мастер-сессия аналитика (#1607, срез 2б): волна едет промптом в
    // живую привязанную сессию — спавна нет, привязка не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &common_raw(), "/tmp/checkout");
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(70, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "reuse — не спавн: счётчик волн не растёт");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "новых сессий нет"
    );
    assert!(
        sessions.specs.lock().unwrap().is_empty(),
        "спеков спавна нет"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "волна доставлена одним промптом");
    assert!(
        prompts[0].starts_with("ses_master|"),
        "волна едет в привязанную сессию: {prompts:?}"
    );
    assert!(
        prompts[0].contains("Analytics wave"),
        "промпт волны, не спавн-промпт стадии: {prompts:?}"
    );
    {
        let inner = state.0.lock().unwrap();
        assert_eq!(inner.analys_loops.len(), 1, "захват волны отмечен");
    }
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(s, _, _)| s == "ses_master"),
        "привязка не переписана при reuse"
    );
}

#[tokio::test]
async fn analyst_wave_defers_on_unknown_master_session_1607() {
    // Liveness неизвестен (#1607): доска откладывается на тик — спавна
    // нет, кулдауны и цикл-гарды не заряжаются («failed spawn не заряжает»).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_ghost", &common_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.liveness_unknown = true;
    let sessions = Arc::new(fake);
    let (u, _) = analyst_uc(
        vec![titled(72, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "без зрения — ни спавна, ни reuse");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "сессий нет");
    assert!(sessions.prompts.lock().unwrap().is_empty(), "промптов нет");
    {
        let inner = state.0.lock().unwrap();
        assert!(
            inner.analys_loops.is_empty(),
            "цикл-гард не заряжен отложкой"
        );
        assert!(inner.analys_ms.is_empty(), "кулдаун не заряжен отложкой");
    }
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(s, _, _)| s == "ses_ghost"),
        "привязка не тронута отложкой"
    );
}

#[tokio::test]
async fn analyst_master_recreated_on_model_divergence_1607() {
    // Расхождение с картой (C1 #1607): модель рождения ≠ карта —
    // пересоздание на модели карты, привязка перезаписывается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(73, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "расхождение модели — пересоздание");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "новая сессия — на модели карты, не рождения"
    );
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(_, m, _)| m == common_raw()),
        "модель рождения в привязке обновлена"
    );
}

#[tokio::test]
async fn analyst_master_recreated_on_checkout_divergence_1607() {
    // Расхождение checkout (Low-1 р.4, прецедент ботов): каталог привязки
    // ≠ конфигу — пересоздание в актуальном каталоге.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst",
        "p",
        "ses_old",
        &flash_raw(),
        "/tmp/stale-checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(74, "заявка", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 1, "расхождение checkout — пересоздание");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(
        specs[0].directory, "/tmp/checkout",
        "новая сессия — в каталоге конфига"
    );
    assert!(
        state
            .master_binding("analyst", "p")
            .is_some_and(|(_, _, c)| c == "/tmp/checkout"),
        "checkout в привязке обновлён"
    );
}

/// Билдер аналитика с компакт-политикой (#1607, срез 4): часы и политика
/// задаются явно — проход проверяется изолированно от волн (пустая доска).
fn analyst_compact_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    clock: Arc<dyn Clock>,
    policy: Option<crate::bots::CompactPolicy>,
    cup: usize,
) -> AnalystUseCase {
    AnalystUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: vec![],
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
        }),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock,
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: policy,
    }
}

/// Зеркало `analyst_compact_uc` (#1661): тот же явный clock/политика/cup,
/// но у ревьювера нет пик-гейта — в структуре нет поля `peak`.
fn review_compact_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    clock: Arc<dyn Clock>,
    policy: Option<crate::bots::CompactPolicy>,
    cup: usize,
) -> AnalystReviewUseCase {
    AnalystReviewUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: vec![],
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
        }),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock,
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup,
        compact: policy,
    }
}

/// Политика прохода тестов: те же числа, что в живом конфиге — idle 4ч,
/// доля 62%, коулдаун 1ч (санкция владельца 25.11 в #1607).
fn compact_policy_1607() -> crate::bots::CompactPolicy {
    crate::bots::CompactPolicy {
        idle_ms: 240 * 60_000,
        min_context_pct: 62.0,
        cooldown_ms: 60 * 60_000,
    }
}

#[tokio::test]
async fn analyst_compact_fires_on_idle_full_session_1607() {
    // Проход (#1607, срез 4): idle-сессия с занятостью выше доли —
    // нативная адмиссия, метка ДО POST (ADR-082).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0); // тишина = всё время тика
    fake.usage.lock().unwrap().insert("ses_master".into(), 70.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 70.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "адмиссия в привязанную сессию"
    );
    assert!(
        state.master_compact_ms("analyst", "p") == 20_000_000,
        "метка коулдауна выставлена"
    );
}

#[tokio::test]
async fn analyst_compact_skips_fresh_session_1607() {
    // Свежая сессия (idle ниже порога) — проход молчит, метки нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(20_000_000); // idle 0
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "свежая сессия — адмиссии нет"
    );
    assert!(
        state.master_compact_ms("analyst", "p") == 0,
        "метка не выставлена"
    );
}

#[tokio::test]
async fn analyst_compact_honours_cooldown_1607() {
    // Коулдаун прошлой адмиссии — повторного выстрела нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    state.set_master_compact_ms("analyst", "p", 20_000_000 - 60_000); // минута назад
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "коулдаун держит повторную адмиссию"
    );
}

#[tokio::test]
async fn analyst_compact_held_when_cup_full_1607() {
    // CUP полон на старте тика — проход откладывается целиком без метки
    // (бот-ветка вне гейта — UC-05: «Ботов не гейти»; гейт только здесь,
    // Low-6 р.4). Занятой слот держит чужая сессия (роль не analyst —
    // alive-скип волны не срабатывает, волн в доске нет).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.extra
        .lock()
        .unwrap()
        .push(fake_session("ses_stage", "developer", "", 100, true));
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        1, // кап занят чужой сессией
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "при полном капе адмиссии нет"
    );
    assert_eq!(
        state.master_compact_ms("analyst", "p"),
        0,
        "отложка метку не ставит — ретрай следующим тиком"
    );
}

#[tokio::test]
async fn analyst_compact_off_without_section_1607() {
    // Секции [compact] нет — проход off: idle-полная сессия не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(state, sessions.clone(), Arc::new(LostClock), None, 7);
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "без секции — no-op"
    );
}

#[tokio::test]
async fn analyst_compact_ignores_foreign_role_bindings_1607() {
    // Форма «роль:проект» (#1634): проход мастер-сессий аналитика не
    // трогает привязки других ролей (префиксный матч lapнул бы
    // analyst-reviewer:* — проект был бы неверен).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_reviewer",
        &smart_raw(),
        "/tmp/checkout",
    );
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state,
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "проход тронул только свою роль"
    );
}

#[tokio::test]
async fn analyst_compact_probe_failure_aborts_whole_pass_1607() {
    // #1607 (тестер-пин): отказ пробы активности по живой привязке —
    // достоверности тишины нет (#1281), проход завершается ЦЕЛИКОМ,
    // а не молча пропускает строку: остальные проекты не адмиссились
    // на этом тике (эталон — бот-супервизор, Unknown ≠ Dead).
    let state = Arc::new(MemState(Mutex::default()));
    // проекты в порядке прохода (sorted): первый — с отказывающей пробой
    state.set_master_binding(
        "analyst",
        "pa",
        "ses_probe_err",
        &flash_raw(),
        "/tmp/checkout",
    );
    state.set_master_binding(
        "analyst",
        "pb",
        "ses_pb_idle",
        &flash_raw(),
        "/tmp/checkout",
    );
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0); // idle достаточен — но проба pa врёт отказом
    fake.activity_fails_sessions
        .lock()
        .unwrap()
        .push("ses_probe_err".into());
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_pb_idle".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = AnalystUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: vec![],
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
        }),
        boards: vec![
            AnalystBoard {
                project: "pb".into(),
                board: "B2".into(),
                checkout: "/tmp/checkout".into(),
            },
            AnalystBoard {
                project: "pa".into(),
                board: "B".into(),
                checkout: "/tmp/checkout".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(LostClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: Some(compact_policy_1607()),
    };
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "отказ пробы — адмиссий нет (проход завершён)"
    );
    assert!(
        state.master_compact_ms("analyst", "pa") == 0
            && state.master_compact_ms("analyst", "pb") == 0,
        "метки не выставлены — ретрай следующим тиком без коулдауна"
    );
}

/// Часы внутри пик-окна и с большим now_ms: idle-порог компакта
/// подтверждён, но запуск хода должен быть отложен окном.
struct PeakCompactClock;
impl Clock for PeakCompactClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 400,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        20_000_000
    }
}

#[tokio::test]
async fn analyst_compact_skips_dead_binding_1661() {
    // Dead-привязка аналитика компактом не трогается (парность с #1634).
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_old", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.dead_sessions.lock().unwrap().push("ses_old".into());
    fake.usage.lock().unwrap().insert("ses_old".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "мёртвая привязка пропущена"
    );
    assert_eq!(state.master_compact_ms("analyst", "p"), 0, "метки нет");
}

#[tokio::test]
async fn analyst_compact_skips_unknown_binding_1661() {
    // Unknown-привязка аналитика не даёт ложной тишины: компакта нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_unknown", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.liveness_unknown = true;
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_unknown".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "недостоверная привязка пропущена"
    );
    assert_eq!(state.master_compact_ms("analyst", "p"), 0, "метки нет");
}

#[tokio::test]
async fn compact_pass_keeps_each_role_event_prefix_1661() {
    // #1661: компакт-проход один, но имена событий двух ролей обязаны
    // остаться своими — префикс задаётся данными вызова, не каналом.
    // Пин ловит случайный `analys.compacted` у ревьювера и наоборот:
    // в обычном cargo test префиксы иначе не проверяются — только
    // гейтованные UWUWU_E2E-стенды (замечание ревью #1661).
    use super::degraded_list_support::{has_exact_field, trap_events};

    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_analyst", &flash_raw(), "/tmp/checkout");
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_reviewer",
        &smart_raw(),
        "/tmp/checkout",
    );
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_analyst".into(), 90.0);
    fake.usage
        .lock()
        .unwrap()
        .insert("ses_reviewer".into(), 90.0);
    let sessions = Arc::new(fake);

    let analyst = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    let reviewer = review_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );

    let (guard_a, recs_a) = trap_events();
    analyst.tick().await.unwrap();
    drop(guard_a);
    let (guard_r, recs_r) = trap_events();
    reviewer.tick().await.unwrap();
    drop(guard_r);

    let a = recs_a.lock().unwrap();
    let r = recs_r.lock().unwrap();
    let has = |recs: &[String], ev: &str| has_exact_field(recs, "event", ev);
    assert!(
        has(&a, "analys.compacted"),
        "аналитик: нет analys.compacted: {a:?}"
    );
    assert!(
        !has(&a, "analys_review.compacted"),
        "аналитик пишет событие ревьювера: {a:?}"
    );
    assert!(
        has(&r, "analys_review.compacted"),
        "ревьювер: нет analys_review.compacted: {r:?}"
    );
    assert!(
        !has(&r, "analys.compacted"),
        "ревьювер пишет событие аналитика: {r:?}"
    );
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_analyst", "ses_reviewer"],
        "обе роли адмитили свою привязку"
    );
}

#[tokio::test]
async fn compact_pass_marks_cooldown_before_failed_post_1661() {
    // ADR-082: метка ставится ДО POST. compact_session упал — коулдаун всё
    // равно стоит, следующий тик не повторяет адмиссию (ветка compact_failed
    // в юнитах недостижима без мока-отказа POST).
    use super::degraded_list_support::{has_exact_field, trap_events};

    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst", "p", "ses_master", &flash_raw(), "/tmp/checkout");
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.compact_fails = true;
    fake.compact_mark_probe = Some((state.clone(), "analyst", "p"));
    fake.usage.lock().unwrap().insert("ses_master".into(), 90.0);
    let sessions = Arc::new(fake);
    let u = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );

    let (guard, recs) = trap_events();
    u.tick().await.unwrap();
    u.tick().await.unwrap();
    drop(guard);

    assert_eq!(
        state.master_compact_ms("analyst", "p"),
        20_000_000,
        "метка коулдауна стоит несмотря на отказ POST"
    );
    let r = recs.lock().unwrap();
    let count = |ev: &str| {
        r.iter()
            .filter(|rec| has_exact_field(&[(**rec).clone()], "event", ev))
            .count()
    };
    assert_eq!(
        sessions.compact_mark_at_post.lock().unwrap().as_slice(),
        [20_000_000],
        "метка видна в момент POST — до адмиссии, не после"
    );
    assert_eq!(
        count("analys.compact_failed"),
        1,
        "compact_failed ровно один — повторный тик погашен коулдауном: {r:?}"
    );
    assert_eq!(count("analys.compacted"), 0, "успешных адмиссий нет: {r:?}");
}

#[tokio::test]
async fn compact_pass_aborts_on_usage_probe_failure_1661() {
    // Отказ пробы занятости завершает проход целиком, а не пропускает одну
    // привязку: после отказа по проекту "a" проект "b" не адмитится.
    let state = Arc::new(MemState(Mutex::default()));
    for (project, session) in [("a", "ses_a"), ("b", "ses_b")] {
        state.set_master_binding("analyst", project, session, &flash_raw(), "/tmp/checkout");
    }
    let mut fake = FakeSessions::new();
    fake.activity_ms = Some(0);
    fake.usage.lock().unwrap().insert("ses_b".into(), 90.0);
    fake.usage.lock().unwrap().insert("ses_a".into(), 90.0);
    fake.usage_fails_sessions
        .lock()
        .unwrap()
        .push("ses_a".into());
    let sessions = Arc::new(fake);
    let board = |p: &str| AnalystBoard {
        project: p.into(),
        board: "B".into(),
        checkout: "/tmp/checkout".into(),
    };
    let base = analyst_compact_uc(
        state.clone(),
        sessions.clone(),
        Arc::new(LostClock),
        Some(compact_policy_1607()),
        7,
    );
    let u = AnalystUseCase {
        boards: vec![board("a"), board("b")],
        ..base
    };
    u.tick().await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "проход завершён — соседний проект не адмитится"
    );
    assert_eq!(
        state.master_compact_ms("analyst", "b"),
        0,
        "метки соседа нет"
    );
}

#[tokio::test]
async fn compact_pass_skips_bad_binding_and_admits_neighbor_1661() {
    // Dead/Unknown-привязка пропускается, соседи продолжаются: при смене
    // `continue` на `return` соседняя адмиссия исчезнет. Хелпер общий —
    // одной роли достаточно.
    for kind in ["dead", "unknown"] {
        let state = Arc::new(MemState(Mutex::default()));
        state.set_master_binding("analyst", "a", "ses_bad", &flash_raw(), "/tmp/checkout");
        state.set_master_binding("analyst", "b", "ses_good", &flash_raw(), "/tmp/checkout");
        let mut fake = FakeSessions::new();
        fake.activity_ms = Some(0);
        fake.usage.lock().unwrap().insert("ses_bad".into(), 90.0);
        fake.usage.lock().unwrap().insert("ses_good".into(), 90.0);
        if kind == "dead" {
            fake.dead_sessions.lock().unwrap().push("ses_bad".into());
        } else {
            fake.unknown_sessions.lock().unwrap().push("ses_bad".into());
        }
        let sessions = Arc::new(fake);
        let board = |p: &str| AnalystBoard {
            project: p.into(),
            board: "B".into(),
            checkout: "/tmp/checkout".into(),
        };
        let base = analyst_compact_uc(
            state.clone(),
            sessions.clone(),
            Arc::new(LostClock),
            Some(compact_policy_1607()),
            7,
        );
        let u = AnalystUseCase {
            boards: vec![board("a"), board("b")],
            ..base
        };
        u.tick().await.unwrap();
        assert_eq!(
            sessions.compacted.lock().unwrap().as_slice(),
            ["ses_good"],
            "{kind}: плохая привязка пропущена, сосед адмитится"
        );
        assert_eq!(
            state.master_compact_ms("analyst", "a"),
            0,
            "{kind}: метки плохой привязки нет"
        );
        assert_eq!(
            state.master_compact_ms("analyst", "b"),
            20_000_000,
            "{kind}: метка соседа стоит"
        );
    }
}

#[tokio::test]
async fn analyst_alive_skip_and_parity() {
    // живой аналитик — волна ждёт («живой» = ход в полёте, busy; #1231)
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::with_live("analyst"));
    sessions
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst".into());
    let (u, _) = analyst_uc(
        vec![titled(1, "a", Status::Analys)],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "живой аналитик — спавна нет");
    assert!(sessions.spawned.lock().unwrap().is_empty());
    // живой ревьювер волну аналитика НЕ блокирует (парность ролей)
    let state2 = Arc::new(MemState(Mutex::default()));
    let sessions2 = Arc::new(FakeSessions::with_live("analyst-reviewer"));
    sessions2
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst-reviewer".into());
    let (u2, _) = analyst_uc(vec![titled(1, "a", Status::Analys)], state2, sessions2);
    assert_eq!(u2.tick().await.unwrap(), 1);
}

#[tokio::test]
async fn analyst_skips_cron_and_empty_titles() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![
            titled(1, "⏰ крон · ран", Status::Analys),
            titled(2, "", Status::Analys),
        ],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "⏰ и пустой тайтл — мимо волны");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_wave_ignores_agent_drafts() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(1, "черновик агента", Status::Draft)],
        state,
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "Draft не входит в волну аналитики"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_cooldown_holds_row() {
    let inner = MemStateInner {
        analys_ms: vec![("B".into(), 1, 2000)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(1, "свежая", Status::Analys)],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "кулдаун 15 минут держит строку");
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analyst_escalates_after_three_cycles() {
    let inner = MemStateInner {
        analys_loops: vec![(1, Status::Analys, 3)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, board) = analyst_uc(
        vec![titled(1, "закольцованная", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    let spawned = u.tick().await.unwrap();
    assert_eq!(spawned, 0, "четвёртая волна не спавнится — эскалация");
    assert!(sessions.spawned.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#1=NeedsAttention"),
        "строка в Needs attention: {:?}",
        *log
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#1=")),
        "коммент владельцу"
    );
    assert!(
        state.0.lock().unwrap().analys_loops.is_empty(),
        "счётчик после эскалации сброшен"
    );
}

#[tokio::test]
async fn analyst_resets_stale_cycle_counter() {
    // строка уехала из цикла (Todo) — счётчик кругов устарел
    let state = analyst_tick_precharged(
        MemStateInner {
            analys_loops: vec![(2, Status::Analys, 2)],
            ..Default::default()
        },
        vec![titled(2, "в пайпе", Status::Todo)],
    )
    .await;
    assert!(
        state.0.lock().unwrap().analys_loops.is_empty(),
        "вне цикла Analys↔Review Analys счётчик сбрасывается"
    );
}

#[tokio::test]
async fn analyst_verdictless_waves_do_not_burn_cycles() {
    // #1241: счётчик цикл-гварда считает реальные круги (строка сходила
    // в Review Analys и вернулась), а не захваты волны: умирающая/без-
    // вердиктная сессия аналитика круг НЕ сжигает — строка ретраится
    // кулдауном, ложной эскалации в Needs attention нет
    use std::sync::atomic::{AtomicU64, Ordering};
    struct AdvClock(AtomicU64);
    impl Clock for AdvClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![titled(1, "заявка", Status::Analys)]),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let clock = Arc::new(AdvClock(AtomicU64::new(2000)));
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: clock.clone(),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    // четыре волны подряд (сессия аналитика гибнет без вердикта, строка
    // не двигается) — старый код сжигал круг за кругом и эскалировал.
    // Мастер-сессия (#1607): ретраи едут в ту же сессию, спавн один.
    for i in 0..4 {
        let got = u.tick().await.unwrap();
        if i == 0 {
            assert_eq!(got, 1, "первая волна — спавн мастер-сессии");
        } else {
            assert_eq!(got, 0, "ретрай — reuse, не спавн (#1607)");
        }
        clock.0.fetch_add(16 * 60_000, Ordering::SeqCst); // кулдаун прошёл
    }
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        1,
        "одна мастер-сессия на все ретраи"
    );
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        4,
        "каждая волна доставлена промптом"
    );
    let rounds = state
        .0
        .lock()
        .unwrap()
        .analys_loops
        .iter()
        .find(|(n, _, _)| *n == 1)
        .map(|(_, _, r)| *r);
    assert_eq!(rounds, Some(0), "захват волны круг не сжигает");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("status#1=")),
        "ложной эскалации нет — строка жива в Analys"
    );
}

/// Скаффолдинг круг-наблюдения (#1241): прелоад пары → тик → пара после.
/// Различие тестов — статус строки и ожидаемая пара.
async fn analyst_pair_after_tick(preload: (Status, u32), row_status: Status) -> (Status, u32) {
    let inner = MemStateInner {
        analys_loops: vec![(1, preload.0, preload.1)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let (u, _) = analyst_uc(
        vec![titled(1, "строка круга", row_status)],
        state.clone(),
        Arc::new(FakeSessions::new()),
    );
    u.tick().await.unwrap();
    let guard = state.0.lock().unwrap();
    guard
        .analys_loops
        .iter()
        .find(|(n, _, _)| *n == 1)
        .map(|(_, st, r)| (*st, *r))
        .unwrap()
}

#[tokio::test]
async fn analyst_real_circle_increments_counter() {
    // #1241: реальный круг — последняя увиденная пара (ReviewAnalys, R),
    // строка снова в Analys: наблюдение инкрементит счётчик
    assert_eq!(
        analyst_pair_after_tick((Status::ReviewAnalys, 1), Status::Analys).await,
        (Status::Analys, 2),
        "реальный круг засчитан, пара — (Analys, 2)"
    );
}

#[tokio::test]
async fn analyst_review_seen_updates_pair_without_increment() {
    // строка ушла в Review Analys — наблюдение фиксирует пару без
    // инкремента: круг завершится только возвратом в Analys
    assert_eq!(
        analyst_pair_after_tick((Status::Analys, 1), Status::ReviewAnalys).await,
        (Status::ReviewAnalys, 1),
        "наблюдение ревью без инкремента"
    );
}

#[tokio::test]
async fn analyst_three_real_rounds_escalate_with_honest_message() {
    // #1241: гвард не вырожден — три РЕАЛЬНЫХ круга (уход в Review Analys
    // и возврат, собранные наблюдением статуса) эскалируют в Needs
    // attention, спавнов после лимита нет, текст коммента владельцу
    // честный («реальных круга», не захваты волн); до лимита строка
    // ретраится волнами как обычно
    use std::sync::atomic::{AtomicU64, Ordering};
    struct AdvClock(AtomicU64);
    impl Clock for AdvClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    let row = |status: Status| vec![titled(1, "закольцованная", status)];
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let clock = Arc::new(AdvClock(AtomicU64::new(2000)));
    let board = |status: Status| {
        Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(row(status)),
            log: Mutex::default(),
            comments: vec![],
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
        })
    };
    let mut u = AnalystUseCase {
        board: board(Status::Analys),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: clock.clone(),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    let pair = |state: &Arc<MemState>| {
        state
            .0
            .lock()
            .unwrap()
            .analys_loops
            .iter()
            .find(|(n, _, _)| *n == 1)
            .map(|(_, st, r)| (*st, *r))
    };
    // захват волны: спавн, пара (Analys, 0), круг не сжигается
    u.tick().await.unwrap();
    assert_eq!(pair(&state), Some((Status::Analys, 0)), "захват без круга");
    let mut cur;
    // круг 1 и круг 2 — пинг-понг: волна на возврате ретраит строку
    for round in 1..=2u32 {
        cur = board(Status::ReviewAnalys);
        u.board = cur.clone();
        u.tick().await.unwrap();
        assert_eq!(
            pair(&state),
            Some((Status::ReviewAnalys, round - 1)),
            "уход в ревью круга {round} зафиксирован"
        );
        clock.0.fetch_add(16 * 60_000, Ordering::SeqCst);
        cur = board(Status::Analys);
        u.board = cur.clone();
        u.tick().await.unwrap();
        assert_eq!(
            pair(&state),
            Some((Status::Analys, round)),
            "круг {round} засчитан"
        );
    }
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        1,
        "захват — один спавн, возвраты едут в ту же мастер-сессию (#1607)"
    );
    // круг 3: возврат инкрементит до лимита — эскалация на том же тике
    cur = board(Status::ReviewAnalys);
    u.board = cur.clone();
    u.tick().await.unwrap();
    assert_eq!(
        pair(&state),
        Some((Status::ReviewAnalys, 2)),
        "уход в ревью круга 3 зафиксирован"
    );
    clock.0.fetch_add(16 * 60_000, Ordering::SeqCst);
    cur = board(Status::Analys);
    u.board = cur.clone();
    u.tick().await.unwrap();
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        1,
        "за лимитом волна не спавнится — и до лимита спавн был один (#1607)"
    );
    let log = cur.log.lock().unwrap().clone(); // борд возврата круга 3 — эскалация здесь
    assert!(
        log.iter().any(|l| l == "status#1=NeedsAttention"),
        "строка ушла в Needs attention: {log:?}"
    );
    let comment = log
        .iter()
        .find(|l| l.starts_with("comment#1="))
        .expect("коммент владельцу есть");
    assert!(
        comment.contains("3 full rounds (Review Analys → Analys)"),
        "текст эскалации честный: {comment:?}"
    );
    assert!(
        !comment.contains("Analys↔Review Analys"),
        "старой формулировки «захваты = круги» нет"
    );
    assert!(
        state.0.lock().unwrap().analys_loops.is_empty(),
        "счётчик после эскалации сброшен"
    );
}

#[tokio::test]
async fn reviewer_spawns_for_review_analys_wave() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state,
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    let specs = sessions.specs.lock().unwrap();
    assert!(matches!(
        specs[0].agent,
        AgentSlot::Role(Agent::AnalystReviewer)
    ));
    assert_eq!(
        specs[0].model,
        uwuwu_domain::SpawnModel::parse(&common_raw())
            .unwrap()
            .model,
        "модель ревьювера аналитики — карта сервера (#1154, #1634 срез 4)"
    );
    assert_eq!(
        specs[0].variant.as_deref(),
        Some(variant_of(&common_raw()).as_str())
    );
}

#[tokio::test]
async fn reviewer_alive_skip_and_cooldown() {
    // парность: живой ревьювер — спавна нет («живой» = ход в полёте, #1231)
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::with_live("analyst-reviewer"));
    sessions
        .busy_ids
        .lock()
        .unwrap()
        .push("ses_live_analyst-reviewer".into());
    let (u, _) = review_uc(vec![titled(1, "x", Status::ReviewAnalys)], state, sessions);
    assert_eq!(u.tick().await.unwrap(), 0);
    // кулдаун по строке
    let inner = MemStateInner {
        analys_review_ms: vec![("B".into(), 1, 2000)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(vec![titled(1, "x", Status::ReviewAnalys)], state, sessions);
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "ретрай умершей сессии — не чаще 15 мин"
    );
}

#[tokio::test]
async fn reviewer_reuses_alive_master_session() {
    // #1634 срез 2: живая привязка — волна едет в ту же сессию, спавна нет.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1, "волна доставлена");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавна нет — reuse"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "ровно один промпт за вход");
    assert!(
        prompts[0].starts_with("ses_master|"),
        "промпт в ту же сессию"
    );
}

#[tokio::test]
async fn reviewer_defers_on_unknown_master_session() {
    // #1634 срез 2: Unknown — ход отложен, привязка и гварды не тронуты.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        liveness_unknown: true,
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "отложка — не спавн и не reuse");
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert!(sessions.prompts.lock().unwrap().is_empty());
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка цела");
    assert_eq!(bound.0, "ses_master", "привязка не портится");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается отложкой"
    );
}

#[tokio::test]
async fn reviewer_recreates_on_model_divergence() {
    // #1634 C1: модель рождения != карты — пересоздание.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.1, common_raw(), "модель перезаписана картой");
}

#[tokio::test]
async fn reviewer_recreates_on_checkout_divergence() {
    // #1634 C1: checkout привязки != checkout конфига — пересоздание.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        &smart_raw(),
        "/stale/checkout",
    );
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 1);
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.2, "/tmp/checkout", "checkout перезаписан конфигом");
}

#[tokio::test]
async fn reviewer_compact_fires_on_idle_master() {
    // #1634 срез 3: idle + занятость — нативный compact мастер-сессии.
    // e2e-контур: мок часов/порогов вместо реальных 240 мин idle.
    use crate::bots::{compact_verdict, CompactFacts, CompactPolicy};
    let policy = CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let facts = CompactFacts {
        busy: false,
        idle_ms: Some(2),
        usage_pct: Some(50.0),
        last_compact_ms: 0,
        now_ms: 100,
    };
    assert!(compact_verdict(&facts, &policy).fire, "матрица стреляет");
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 50.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0, "волны нет — только компакт");
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_master"],
        "одна адмиссия компакта"
    );
    assert!(state.master_compact_ms("analyst-reviewer", "p") > 0);
}

#[tokio::test]
async fn reviewer_prompt_fail_in_reuse_charges_nothing() {
    // Common-2 ревью: промпт в живую сессию упал — гварды и кулдаун
    // не заряжаются, ретрай следующим тиком.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        prompt_fails: true,
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "доставка не удалась");
    assert!(sessions.spawned.lock().unwrap().is_empty(), "спавна нет");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается промпт-фейлом"
    );
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "цикл-гвард не заряжается промпт-фейлом"
    );
    assert_eq!(
        state
            .master_binding("analyst-reviewer", "p")
            .expect("привязка цела")
            .0,
        "ses_master"
    );
}

#[tokio::test]
async fn reviewer_prompt_fail_in_recreate_keeps_binding_for_retry() {
    // Common-2 ревью: create удался, промпт упал — привязка уже
    // перезаписана (ретрай reuse), гварды не заряжены.
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions {
        prompt_fails: true,
        ..FakeSessions::new()
    });
    let (u, _) = review_uc(
        vec![titled(1, "проработанная", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(u.tick().await.unwrap(), 0, "доставка не удалась");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1, "спавн был");
    assert!(
        state.0.lock().unwrap().analys_review_ms.is_empty(),
        "кулдаун не заряжается промпт-фейлом"
    );
    let bound = state
        .master_binding("analyst-reviewer", "p")
        .expect("привязка есть");
    assert_eq!(bound.0, "ses_1", "следующий тик reuse-ит свежую сессию");
}

#[tokio::test]
async fn reviewer_compact_skips_dead_binding() {
    // Common-2 ревью: Dead-привязка компактом не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_old",
        "zai-coding-plan/glm-5.3-flash#high",
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_old".into());
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_old".into(), 90.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let policy = crate::bots::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "адмиссий нет"
    );
}

#[tokio::test]
async fn reviewer_compact_skips_unknown_binding() {
    // Common-2 ревью: Unknown-привязка компактом не трогается.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        liveness_unknown: true,
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 90.0);
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let policy = crate::bots::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "адмиссий нет"
    );
}

#[tokio::test]
async fn reviewer_compact_held_when_cup_full() {
    // Common-2 ревью: полный CUP откладывает весь компакт-проход.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding(
        "analyst-reviewer",
        "p",
        "ses_master",
        &common_raw(),
        "/tmp/checkout",
    );
    let sessions = Arc::new(FakeSessions {
        activity_ms: Some(0),
        ..FakeSessions::new()
    });
    sessions
        .usage
        .lock()
        .unwrap()
        .insert("ses_master".into(), 90.0);
    sessions
        .extra
        .lock()
        .unwrap()
        .push(fake_session("ses_busy", "developer", "", 0, true));
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let policy = crate::bots::CompactPolicy {
        idle_ms: 1,
        min_context_pct: 1.0,
        cooldown_ms: 0,
    };
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 1,
        compact: Some(policy),
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "проход отложен капом"
    );
    assert_eq!(
        state.master_compact_ms("analyst-reviewer", "p"),
        0,
        "метка не ставится"
    );
}

#[tokio::test]
async fn reviewer_prunes_orphan_project_binding() {
    // Low-1 ревью: проект ушел из конфига — сирота сносится, чужая роль цела.
    let state = Arc::new(MemState(Mutex::default()));
    state.set_master_binding("analyst-reviewer", "gone", "ses_gone", "m", "/c");
    state.set_master_binding("analyst-reviewer", "p", "ses_p", "m", "/c");
    state.set_master_binding("analyst", "gone", "ses_a", "m", "/c");
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeBoard {
        rows: vec![].into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let u = AnalystReviewUseCase {
        board,
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        compact: None,
    };
    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        state.master_binding("analyst-reviewer", "gone").is_none(),
        "сирота снесена"
    );
    assert!(
        state.master_binding("analyst-reviewer", "p").is_some(),
        "живая цела"
    );
    assert!(
        state.master_binding("analyst", "gone").is_some(),
        "чужая роль не тронута"
    );
}

#[tokio::test]
async fn full_circle_wave_then_review() {
    // полный круг на моках: create-эквивалент (Analys) → волна аналитика →
    // «аналитик» перевёл в Review Analys → ревьювер → approve → Todo
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    let (a, aboard) = analyst_uc(
        vec![titled(7, "заявка агента", Status::Analys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(a.tick().await.unwrap(), 1, "волна забрала заявку");
    // «аналитик» отработал: проработано → Review Analys
    aboard
        .set_status("B", 7, Status::ReviewAnalys)
        .await
        .unwrap();
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    // повторный тик аналитика: строка уже в Review Analys — волна пуста
    assert_eq!(a.tick().await.unwrap(), 0);
    // ревьювер забирает волну
    let (r, rboard) = review_uc(
        vec![titled(7, "заявка агента", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(r.tick().await.unwrap(), 1, "парная сессия ревьювера");
    // «ревьювер» approve → Todo
    rboard.set_status("B", 7, Status::Todo).await.unwrap();
    assert_eq!(
        sessions.spawned.lock().unwrap().len(),
        2,
        "аналитик + ревьювер: одна сессия на роль"
    );
    // следующий тик ревьювера: очередь пуста
    assert_eq!(r.tick().await.unwrap(), 0);
}

// ===== Дельта ревью PR #343: charge-after-spawn, гвард ревью-контура, мультиборд =====

/// Гейтвей с падающим create_session (сбой спавна).
struct FailingCreate;

#[async_trait::async_trait]
impl AgentSessionGateway for FailingCreate {
    async fn create_session(&self, _s: &SessionSpec) -> UsecaseResult<String> {
        Err(crate::error::UsecaseError::Session(
            "бюджет исчерпан (мок)".into(),
        ))
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(
        &self,
        _s: &str,
    ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
}

/// Доски с раздельными строками (мультиборд-кейс C3).
struct FakeMultiBoard {
    boards: Vec<(String, Vec<Task>)>,
    /// доски, чтение которых падает (кейс prune при частичном сбое)
    fail_reads: Vec<String>,
    log: Mutex<Vec<String>>,
    /// поля строк для enrichment (#1586): issue_fields возвращает
    /// сохранённое — apply_fields при enrichment не стирает ячейки стадий
    fields: std::collections::HashMap<u64, uwuwu_domain::TaskFields>,
    /// хвост комментов по номерам строк (wakeup-сценарии #1586)
    comments: std::collections::HashMap<u64, Vec<CommentRef>>,
}

#[async_trait]
impl TaskBoardRepo for FakeMultiBoard {
    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        if self.fail_reads.iter().any(|b| b == board) {
            return Err(crate::error::UsecaseError::Board(format!(
                "{board}: GitHub API (мок)"
            )));
        }
        Ok(self
            .boards
            .iter()
            .find(|(b, _)| b == board)
            .map(|(_, rows)| rows.clone())
            .unwrap_or_default())
    }
    async fn set_status(
        &self,
        _b: &str,
        n: u64,
        s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        self.log.lock().unwrap().push(format!("status#{n}={s:?}"));
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(s).to_string(),
        })
    }
    async fn row_status(&self, board: &str, n: u64) -> UsecaseResult<Option<Status>> {
        Ok(self
            .boards
            .iter()
            .find(|(b, _)| b == board)
            .and_then(|(_, rows)| rows.iter().find(|t| t.number() == n))
            .map(|t| t.status()))
    }
    async fn row_exists(&self, board: &str, n: u64) -> UsecaseResult<bool> {
        Ok(self
            .boards
            .iter()
            .find(|(b, _)| b == board)
            .map(|(_, rows)| rows.iter().any(|t| t.number() == n))
            .unwrap_or(false))
    }
    async fn set_session(&self, _b: &str, _n: u64, _s: Slot, _sess: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_branch(&self, _: &str, _: u64, _: &uwuwu_domain::BranchName) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_pr(&self, _: &str, _: u64, _: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _p: Option<&str>,
        _a: Option<bool>,
        _d: Option<bool>,
        _f: Option<bool>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }

    async fn clear_session(&self, _b: &str, _n: u64, _s: Slot) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issue_fields(&self, n: u64) -> UsecaseResult<TaskFields> {
        Ok(self.fields.get(&n).cloned().unwrap_or_default())
    }
    async fn post_comment(&self, n: u64, _body: &str) -> UsecaseResult<String> {
        self.log.lock().unwrap().push(format!("comment#{n}"));
        Ok(format!("multi-comment#{n}"))
    }
    async fn close_issue(&self, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, n: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(self.comments.get(&n).cloned().unwrap_or_default())
    }
    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<crate::ports::IssueView> {
        let task = self
            .boards
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .find(|t| t.number() == n)
            .cloned()
            .unwrap_or_else(|| Task::new(n, String::new(), Status::Empty));
        Ok(crate::ports::IssueView {
            task,
            body: String::new(),
            comments: vec![],
        })
    }
    async fn create_issue(
        &self,
        _b: &str,
        _p: &str,
        _title: &str,
        _body: &str,
        _kind: Option<&str>,
    ) -> UsecaseResult<u64> {
        Ok(1)
    }
    async fn set_issue_type(&self, _n: u64, _kind: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn rename_issue(&self, _n: u64, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn patch_cells(&self, _n: u64, _m: crate::ports::FmMutator) -> UsecaseResult<()> {
        Ok(())
    }
    async fn close_issue_ext(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }
    async fn replace_body(&self, _n: u64, _b: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

#[tokio::test]
async fn analyst_failed_spawn_does_not_charge_cycle_or_cooldown() {
    // канон tick_tests failed_spawn_does_not_charge_loop_or_cooldown:
    // сбой гейтвея не сжигает круг волны и не заряжает кулдаун строки
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _) = analyst_uc(
        vec![titled(1, "a", Status::Analys)],
        state.clone(),
        Arc::new(FailingCreate),
    );
    assert!(u.tick().await.is_err(), "гейтвей упал — тик с ошибкой");
    let inner = state.0.lock().unwrap();
    assert!(inner.analys_loops.is_empty(), "круг волны не сожжён");
    assert!(inner.analys_ms.is_empty(), "кулдаун не заряжен");
}

#[tokio::test]
async fn reviewer_failed_spawn_does_not_charge_loop_or_cooldown() {
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _) = review_uc(
        vec![titled(1, "x", Status::ReviewAnalys)],
        state.clone(),
        Arc::new(FailingCreate),
    );
    assert!(u.tick().await.is_err(), "гейтвей упал — тик с ошибкой");
    let inner = state.0.lock().unwrap();
    assert!(
        inner.analys_review_loops.is_empty(),
        "попытка ревью не сожжена"
    );
    assert!(inner.analys_review_ms.is_empty(), "кулдаун не заряжен");
}

#[tokio::test]
async fn reviewer_loop_escalates_repeated_spawns() {
    // R2-C2: ревьювер-спавны при неизменном статусе — SpawnLoop (порог >4,
    // канон слотовых спавнов); систематически умирающий ревьювер не ретраится вечно
    let inner = MemStateInner {
        analys_review_loops: vec![(1, Status::ReviewAnalys, 4)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, board) = review_uc(
        vec![titled(1, "застрявшая", Status::ReviewAnalys)],
        state.clone(),
        sessions.clone(),
    );
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "пятый спавн запрещён — эскалация"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l == "status#1=NeedsAttention"),
        "{:?}",
        *log
    );
    assert!(log.iter().any(|l| l.starts_with("comment#1")));
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "счётчик после эскалации сброшен"
    );
    assert!(
        state.0.lock().unwrap().own.is_empty(),
        "фабричный пост эскалации мимо реестра серверных постов (#1204) — \
         сигнал будит адресата как foreign"
    );
}

#[tokio::test]
async fn analyst_wave_per_board_own_checkout_and_project() {
    // R2-C3: чекаут/проект/методичка — своей доски, не первой строки волны
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            ("B1".into(), vec![titled(1, "проект-один", Status::Analys)]),
            ("B2".into(), vec![titled(2, "проект-два", Status::Analys)]),
        ],
        fail_reads: vec![],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "proj-1".into(),
                board: "B1".into(),
                checkout: "/checkout-1".into(),
            },
            AnalystBoard {
                project: "proj-2".into(),
                board: "B2".into(),
                checkout: "/checkout-2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        state: Arc::new(MemState(Mutex::default())),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    assert_eq!(u.tick().await.unwrap(), 2, "по сессии на доску");
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs[0].directory, "/checkout-1");
    assert_eq!(specs[1].directory, "/checkout-2");
    let prompts = sessions.prompts.lock().unwrap();
    assert!(prompts[0].contains("proj-1"), "{}", prompts[0]);
    assert!(prompts[0].contains("#1"));
    assert!(prompts[1].contains("proj-2"), "{}", prompts[1]);
    assert!(prompts[1].contains("#2"));
}

#[tokio::test]
async fn analyst_prunes_loops_of_gone_rows() {
    // R2-L3: строка удалена с доски — счётчик из state вычищается
    let inner = MemStateInner {
        analys_loops: vec![(9, Status::Analys, 1)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(1, "живая", Status::Analys)],
        state.clone(),
        sessions,
    );
    u.tick().await.unwrap();
    let inner = state.0.lock().unwrap();
    assert!(
        !inner.analys_loops.iter().any(|(n, _, _)| *n == 9),
        "счётчик мёртвой строки вычищен: {:?}",
        inner.analys_loops
    );
    assert!(
        inner.analys_loops.iter().any(|(n, _, _)| *n == 1),
        "счётчик живой строки на месте"
    );
}

// ===== Дельта ревью R2: пары гвардов не разъезжаются, сброс на выходе, prune обоих =====

#[tokio::test]
async fn reviewer_guard_resets_when_row_leaves_review_analys() {
    // R2-C1: легитимный перезаход (ревьювер вернул в Analys) — счётчик
    // ревью-спавнов с нуля, ложной эскалации дорабатываемых строк нет
    let inner = MemStateInner {
        analys_review_loops: vec![(5, Status::ReviewAnalys, 3)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(5, "на доработке", Status::Analys)],
        state.clone(),
        sessions,
    );
    u.tick().await.unwrap();
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "счётчик ревью-спавнов сброшен при выходе из Review Analys"
    );
}

#[tokio::test]
async fn reviewer_guard_survives_while_row_in_review_analys() {
    // живой умирающий ревьювер: строка НЕ покидала Review Analys —
    // счётчик копится (гвард R1-C2 работает)
    let inner = MemStateInner {
        analys_review_loops: vec![(7, Status::ReviewAnalys, 2)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(
        vec![titled(7, "ждёт ревью", Status::ReviewAnalys)],
        state.clone(),
        sessions,
    );
    u.tick().await.unwrap();
    assert_eq!(
        state.0.lock().unwrap().analys_review_loops.len(),
        1,
        "строка в Review Analys — счётчик не тронут"
    );
}

#[tokio::test]
async fn analyst_prunes_review_loops_of_gone_rows() {
    // R2-L1: review-loop ключи ушедших строк вычищаются вместе с аналитическими
    let state = analyst_tick_precharged(
        MemStateInner {
            analys_review_loops: vec![(9, Status::ReviewAnalys, 1)],
            ..Default::default()
        },
        vec![titled(1, "живая", Status::Analys)],
    )
    .await;
    assert!(
        state.0.lock().unwrap().analys_review_loops.is_empty(),
        "мёртвый review-loop вычищен"
    );
}

#[tokio::test]
async fn prune_skipped_when_a_board_read_fails() {
    // дельта R3-L2: непрочитанная доска → её строки не в live-наборе;
    // prune откладывается, счётчики живых строк доски не стираются
    let inner = MemStateInner {
        analys_loops: vec![(1, Status::Analys, 2)],
        ..Default::default()
    };
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let board = Arc::new(FakeMultiBoard {
        // #1 в Review Analys: мимо волны и мимо stale-сброса — тик изменяет
        // только prune, который при сбое B2 откладывается
        boards: vec![
            (
                "B1".into(),
                vec![titled(1, "живая застрявшая", Status::ReviewAnalys)],
            ),
            ("B2".into(), vec![titled(2, "живая вторая", Status::Analys)]),
        ],
        fail_reads: vec!["B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![
            AnalystBoard {
                project: "p".into(),
                board: "B1".into(),
                checkout: "/c1".into(),
            },
            AnalystBoard {
                project: "p".into(),
                board: "B2".into(),
                checkout: "/c2".into(),
            },
        ],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        cup: 7,
        peak: PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 0,
        },
        compact: None,
    };
    u.tick().await.unwrap();
    assert!(
        state
            .0
            .lock()
            .unwrap()
            .analys_loops
            .iter()
            .any(|(n, _, r)| *n == 1 && *r == 2),
        "счётчик живой строки прочитанной доски B1 не стёрт (prune отложен из-за сбоя B2)"
    );
}

/// Заглушка issue-полей: close-путь полей не пишет.
struct FakeFields;

#[async_trait]
impl crate::ports::IssueFieldStore for FakeFields {
    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(Default::default())
    }
}

/// Доска с per-board валидацией мутаций (как живой GitHubHub: set_status
/// на номер, не живущий на доске — громкая ошибка «строка не на доске»).
struct CloseBoard {
    boards: Vec<(String, Vec<u64>)>,
    log: Mutex<Vec<String>>,
}

impl CloseBoard {
    fn board_of(&self, board: &str) -> UsecaseResult<&Vec<u64>> {
        self.boards
            .iter()
            .find(|(b, _)| b == board)
            .map(|(_, rows)| rows)
            .ok_or_else(|| crate::error::UsecaseError::Board(format!("нет доски {board}")))
    }
}

#[async_trait]
impl TaskBoardRepo for CloseBoard {
    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        let rows = self.board_of(board)?;
        Ok(rows
            .iter()
            .map(|n| Task::new(*n, format!("строка {n}"), Status::Todo))
            .collect())
    }
    async fn set_status(
        &self,
        b: &str,
        n: u64,
        s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        if !self.board_of(b)?.contains(&n) {
            return Err(crate::error::UsecaseError::Board(format!(
                "строка #{n} не на доске «{b}»"
            )));
        }
        self.log.lock().unwrap().push(format!("status#{n}={s:?}"));
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(s).to_string(),
        })
    }
    async fn row_status(&self, board: &str, n: u64) -> UsecaseResult<Option<Status>> {
        Ok(self.board_of(board)?.contains(&n).then_some(Status::Todo))
    }
    async fn row_exists(&self, board: &str, n: u64) -> UsecaseResult<bool> {
        Ok(self.board_of(board)?.contains(&n))
    }
    async fn set_session(&self, _: &str, _: u64, _: Slot, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_branch(&self, _: &str, _: u64, _: &uwuwu_domain::BranchName) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_pr(&self, _: &str, _: u64, _: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _p: Option<&str>,
        _a: Option<bool>,
        _d: Option<bool>,
        _f: Option<bool>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }

    async fn clear_session(&self, _: &str, _: u64, _: Slot) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issue_fields(&self, _: u64) -> UsecaseResult<TaskFields> {
        Ok(TaskFields::default())
    }
    async fn post_comment(&self, _: u64, _: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
    async fn close_issue(&self, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, _: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(vec![])
    }
    async fn read_issue(&self, _: &str, _: u64) -> UsecaseResult<crate::ports::IssueView> {
        Err(crate::error::UsecaseError::Board("мок".into()))
    }
    async fn create_issue(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> UsecaseResult<u64> {
        Ok(1)
    }
    async fn set_issue_type(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn rename_issue(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn patch_cells(&self, _: u64, _: crate::ports::FmMutator) -> UsecaseResult<()> {
        Ok(())
    }
    async fn close_issue_ext(&self, _: u64, _: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }
    async fn replace_body(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

#[tokio::test]
async fn task_close_resolves_board_of_the_row_multiboard() {
    // регресс-пин #1135 (живой прогон): вердикт аналитика «дубль/мусор →
    // task_close not_planned» обязан работать на любой доске волны
    // (мультиборд C3), а не только на первой доске конфига. Живой факт:
    // close(number) резолвит первую доску конфига и падает «строка #N
    // не на доске «Задачи uwuwu»» для строк второй доски — дубль
    // остаётся в Analys, цикл-гвард эскалирует владельцу.
    // Ожидаемое поведение: close резолвит доску строки (или идемпотентно
    // Done на всех досках конфига) и закрывает строку второй доски.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "B1".into()), ("origa".into(), "B2".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;
    writer
        .close(5, true)
        .await
        .expect("close строки второй доски волны — вердикт аналитика «дубль»");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|e| e == "status#5=Done"),
        "строка дубля на второй доске переведена в Done, лог: {log:?}"
    );
    assert!(
        log.iter().all(|e| !e.contains("status#1=")),
        "строки первой доски close не трогает, лог: {log:?}"
    );
}

#[tokio::test]
async fn task_close_row_on_first_board_still_closes_there() {
    // ветка скан-цикла close (#1135): строка первой доски конфига
    // закрывается как раньше — мультиборд-скан не сломал старое поведение.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "B1".into()), ("origa".into(), "B2".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;

    // Act
    writer
        .close(1, false)
        .await
        .expect("close строки первой доски");

    // Assert
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|e| e == "status#1=Done"),
        "строка первой доски переведена в Done на её доске, лог: {log:?}"
    );
    assert!(
        log.iter().all(|e| !e.contains("status#5=")),
        "вторая доска close не трогает, лог: {log:?}"
    );
}

#[tokio::test]
async fn task_close_missing_row_is_a_loud_error_without_mutations() {
    // ветка скан-цикла close (#1135): строки нет ни на одной доске
    // конфига — громкая ошибка, ни одна доска не мутирована.
    let board = Arc::new(CloseBoard {
        boards: vec![("B1".into(), vec![1]), ("B2".into(), vec![5])],
        log: Mutex::default(),
    });
    let fields: Arc<dyn crate::ports::IssueFieldStore> = Arc::new(FakeFields);
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "B1".into()), ("origa".into(), "B2".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
    };
    use crate::tasks::write::TaskWriter;

    // Act
    let result = writer.close(99, true).await;

    // Assert
    let err = result.unwrap_err().to_string();
    assert!(err.contains("#99"), "отказ называет искомую строку: {err}");
    let log = board.log.lock().unwrap();
    assert!(
        log.is_empty(),
        "промах close не мутирует доски, лог: {log:?}"
    );
}

// ===== Тайтлы вневых ролей — эмодзи-маркер (#1212): спавн-тайтл каждой
// роли несёт маркер таблицы Agent::emoji; если маппинг отломают — тест падает.

/// Часы с большим now_ms — сценарий протухшего следа (зомби-страховка).
struct LateClock;
impl Clock for LateClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        20_000_000
    }
}

fn tick_with_clock(
    rows: Vec<Task>,
    sessions: FakeSessions,
    state: Arc<MemState>,
    clock: Arc<dyn Clock>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: prs.clone(),
        clock,
        state,
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    (u, board, sessions, prs)
}

#[tokio::test]
async fn reviewer_env_session_does_not_hold_dev_spawn() {
    // ревьювер, досматривающий вердикт прошлого раунда (та же env-
    // директория), спавн дева не держит — семьи разные
    let sessions =
        FakeSessions::with_env_session("ses_rev", "/tmp/env/52", "code-quality-reviewer", "", 2000);
    let (u, _, _, _) = usecase_with_sessions(
        vec![task(52, Status::InProgress)],
        PrState::Missing,
        sessions,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "чужая семья не держит дев-спавн");
    assert_eq!(out.held_live, 0);
}

#[tokio::test]
async fn enrichment_failure_skips_row() {
    // отказ enrichment (#1163): строка пропущена тиком — решение по
    // невидимым ячейкам не принимается, дубль-спавн не случается
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![task(57, Status::InProgress)]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: true,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.enrich_skipped, 1, "строка пропущена, не решена");
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "спавна по невидимым ячейкам нет"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "доска не мутируется по неполным данным"
    );
}

#[test]
fn env_repo_dir_formula_is_pinned() {
    // ревью Low: формула env-директории одна — спавн и гард строят путь
    // одной функцией; формат пинится тестом (расхождение = тихая слепота)
    assert_eq!(board_plan().env_repo_dir(50), "/tmp/env/50");
    assert_eq!(board_plan().env_repo_dir(1), "/tmp/env/1");
}

/// Активная строка с привязанной dev-сессией (busy-актив при
/// idle_reply=false).
fn row_with_session(n: u64, session: &str, priority: Priority) -> Task {
    let mut t = task(n, Status::InProgress);
    t.set_priority(priority);
    let mut f = TaskFields::default();
    f.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// Живая busy-сессия исполнителя (union-скан #1231: outcome пуст, ход в
/// полёте — busy держит кап).
fn live_busy(sessions: &Arc<FakeSessions>, id: &str) {
    sessions.live.lock().unwrap().push(LiveSighting {
        id: id.into(),
        agent: String::new(),
        directory: String::new(),
        outcome: String::new(),
        updated_ms: 0,
        total_tokens: 0,
    });
    sessions.busy_ids.lock().unwrap().push(id.into());
}

/// Полная метка busy-хвоста исполнителя (union-скан тика).
fn busy_exactly(sessions: &FakeSessions, ids: &[String]) {
    *sessions.busy_ids.lock().unwrap() = ids.to_vec();
}

/// Погасить сессию в db-смысле: после delete исполнителя serve 404-ит
/// GET сессии (liveness Dead), сессия не в списке (second source чист).
fn mark_dead(sessions: &FakeSessions, id: &str) {
    sessions.dead_sessions.lock().unwrap().push(id.into());
}

/// Ячейка жертвы по доске (Mutex rows — фидельность hub).
fn victim_cell(board: &FakeBoard) -> Option<String> {
    let rows = board.rows.lock().unwrap();
    rows.iter()
        .find(|t| t.number() == 1)
        .and_then(|t| t.session_of(Slot::Dev))
        .map(|s| s.to_string())
}

/// Доска между тиками: гашение сняло ячейку, спавн вернул (как hub).
fn set_row_cell(board: &FakeBoard, n: u64, slot: Slot, s: Option<&str>) {
    let mut rows = board.rows.lock().unwrap();
    if let Some(t) = rows.iter_mut().find(|t| t.number() == n) {
        let mut f = TaskFields::default();
        if let Some(s) = s {
            f.set_session(slot, uwuwu_domain::SessionRef::parse(s).unwrap());
        } else {
            f.clear_session(slot);
        }
        t.apply_fields(f);
    }
}

fn set_victim_cell(board: &FakeBoard, s: Option<&str>) {
    set_row_cell(board, 1, Slot::Dev, s);
}

/// Движущиеся часы (#1412): now_ms растёт с каждым тиком (шаг 20 мин —
/// больше кулдауна спавна), utc_minute фиксирован вне пик-окна — кулдаун
/// не стопорит возвраты жертвы, пик-окно не вмешивается.
struct AdvancingClock(std::sync::Mutex<u64>);
impl crate::ports::Clock for AdvancingClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        *self.0.lock().unwrap()
    }
}

/// Транспортный отказ executor'а — факт тика поимённо (#1312): громкость
/// (порог/анти-повтор) и ТГ-сигнал живут в tick_loop (main.rs), тик несёт
/// имена отказавших — один источник факта, дубль-детекции нет.
#[tokio::test]
async fn executor_failure_lands_in_outcome_by_name() {
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![]),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions {
        list_fails: true,
        ..FakeSessions::new()
    });
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.executors_failed,
        vec!["default".to_string()],
        "отказ union-скана — имя executor'а в outcome"
    );
}

/// Отказ named-исполнителя изолирован от здорового пира (#1263-карта,
/// #1312): в отказ-список попадает только реальный виновник — сигнал
/// громкости не назовёт здорового.
#[tokio::test]
async fn named_executor_failure_is_isolated_from_healthy_peer() {
    let default_gw = Arc::new(FakeSessions::new());
    let named_gw = Arc::new(FakeSessions {
        list_fails: true,
        ..FakeSessions::new()
    });
    let u = TickUseCase {
        board: Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![]),
            log: Mutex::default(),
            comments: Vec::default(),
            fields_fails: false,
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
        }),
        sessions: Arc::new(SessionRouter::new(
            "kisa",
            default_gw.clone(),
            vec![(
                "1xgames".to_string(),
                named_gw.clone() as Arc<dyn AgentSessionGateway>,
            )],
            std::collections::HashMap::from([(
                "1xgames".to_string(),
                named_gw.clone() as Arc<dyn AgentSessionGateway>,
            )]),
        )),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    let out = u.run(&routed_plan(Mode::Live)).await.unwrap();
    assert_eq!(
        out.executors_failed,
        vec!["1xgames".to_string()],
        "здоровый пир не попадает в отказ-список"
    );
}

// ===== Изоляция фейла чтения доски (#1503) =====

/// Тик-юзкейс на мультиборде (#1503): per-board read_board (fail_reads).
fn multi_board_usecase(board: Arc<FakeMultiBoard>) -> TickUseCase {
    multi_board_usecase_with(
        board,
        Arc::new(FakeSessions::new()),
        Arc::new(MemState(Mutex::default())),
    )
}

/// Вариант с хэндлами сессий и state — wakeup/порядок-сценарии (#1586)
/// управляют фейками и пресетят last_seen_status.
fn multi_board_usecase_with(
    board: Arc<FakeMultiBoard>,
    sessions: Arc<FakeSessions>,
    state: Arc<MemState>,
) -> TickUseCase {
    multi_board_usecase_with_clock(board, sessions, state, Arc::new(FixedClock))
}

/// Вариант с настраиваемым клоком: сталл-сценарии считают тишину от
/// now_ms клока, фиксированные 2000 мс FixedClock мягкий порог
/// (15 мин) не проходят.
fn multi_board_usecase_with_clock(
    board: Arc<FakeMultiBoard>,
    sessions: Arc<FakeSessions>,
    state: Arc<MemState>,
    clock: Arc<dyn Clock>,
) -> TickUseCase {
    TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs: Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
        }),
        clock,
        state,
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    }
}

/// План на две доски (#1503): B1 — здоровая, B2 — падающая в сценарии.
fn two_board_plan(mode: Mode) -> TickPlan {
    TickPlan {
        mode,
        policy: SpawnPolicy {
            cup: 7,
            peak: PeakWindow {
                enabled: false,
                start_min: 0,
                end_min: 0,
            },
        },
        boards: vec![
            BoardPlan {
                project: "p1".into(),
                board: "B1".into(),
                repo: "a/c".into(),
                checkout: "/tmp/c1".into(),
                env_root: "/tmp/env".into(),
            },
            BoardPlan {
                project: "p2".into(),
                board: "B2".into(),
                repo: "a/c".into(),
                checkout: "/tmp/c2".into(),
                env_root: "/tmp/env".into(),
            },
        ],
    }
}

/// 502 одной доски не роняет тик (#1503): строки здоровой доски прочитаны
/// и обработаны (decide по прочитанным), упавшая — warn-событие
/// (board.read_failed) + имя в outcome; ретрай — следующий тик (poll 180 c).
#[tokio::test]
async fn one_board_read_failure_does_not_kill_tick() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            (
                "B1".into(),
                vec![task(1, Status::Todo), task(2, Status::Todo)],
            ),
            ("B2".into(), vec![task(3, Status::Todo)]),
        ],
        fail_reads: vec!["B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = multi_board_usecase(board);
    let out = u
        .run(&two_board_plan(Mode::Live))
        .await
        .expect("фейл одной доски не роняет тик");
    assert_eq!(
        out.boards_failed,
        vec!["B2".to_string()],
        "фейл доски — имя в outcome"
    );
    assert_eq!(
        out.rows_total, 2,
        "строки здоровой доски посчитаны, упавшей — нет"
    );
    assert_eq!(out.observed, 2, "decide прошёл по строкам здоровой доски");
}

/// Полный отказ чтения — громкий tick.failed сохраняется (#1503):
/// изоляция не маскирует полный отказ «успешным» пустым тиком.
#[tokio::test]
async fn total_board_read_failure_is_loud_tick_failed() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            ("B1".into(), vec![task(1, Status::Todo)]),
            ("B2".into(), vec![task(2, Status::Todo)]),
        ],
        fail_reads: vec!["B1".into(), "B2".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let u = multi_board_usecase(board);
    let err = u
        .run(&two_board_plan(Mode::Live))
        .await
        .expect_err("полный отказ — Err наверх (tick.failed)");
    let msg = err.to_string();
    assert!(
        msg.contains("B1") && msg.contains("B2"),
        "ошибка называет все упавшие доски: {msg}"
    );
}

/// Форма инцидента 22–23.11 (наблюдение прода): падает несколько досок,
/// но не все — тик выживает, outcome называет весь состав упавших
/// (#1503; ~50% запросов — 502, состав падающих досок меняется между
/// прогонами).
#[tokio::test]
async fn several_boards_read_failure_tick_survives_with_full_composition() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![
            (
                "B1".into(),
                vec![task(1, Status::Todo), task(2, Status::Todo)],
            ),
            ("B2".into(), vec![task(3, Status::Todo)]),
            (
                "B3".into(),
                vec![task(4, Status::Todo), task(5, Status::Todo)],
            ),
        ],
        fail_reads: vec!["B2".into(), "B3".into()],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let mut plan = two_board_plan(Mode::Live);
    plan.boards.push(BoardPlan {
        project: "p3".into(),
        board: "B3".into(),
        repo: "a/c".into(),
        checkout: "/tmp/c3".into(),
        env_root: "/tmp/env".into(),
    });
    let u = multi_board_usecase(board);
    let out = u
        .run(&plan)
        .await
        .expect("падение двух досок из трёх не роняет тик");
    assert_eq!(
        out.boards_failed,
        vec!["B2".to_string(), "B3".to_string()],
        "outcome называет весь состав упавших, порядок — порядок плана"
    );
    assert_eq!(out.rows_total, 2, "посчитаны строки только здоровой доски");
    assert_eq!(out.observed, 2, "decide прошёл по строкам здоровой доски");
}

/// Пустой план — легитимный пустой тик (#1503): гвард полного отказа
/// не триггерит на плане без досок («boards.is_empty()» сам по себе —
/// не отказ).
#[tokio::test]
async fn empty_plan_is_legit_empty_tick_without_guard_trip() {
    let board = Arc::new(FakeMultiBoard {
        boards: vec![],
        fail_reads: vec![],
        log: Mutex::default(),
        fields: Default::default(),
        comments: Default::default(),
    });
    let mut plan = two_board_plan(Mode::Live);
    plan.boards.clear();
    let u = multi_board_usecase(board);
    let out = u
        .run(&plan)
        .await
        .expect("план без досок — Ok, гвард не срабатывает");
    assert!(
        out.boards_failed.is_empty(),
        "упавших досок нет — изоляции здесь нет и быть не должно"
    );
    assert_eq!(out.rows_total, 0, "строк нет");
}

// ===== Dead-session доставка: маршрутизация потери сессии (#1288) =====

/// Часы с большим now_ms — тишина сессии ≥ сталл-порогов (сталл-ветка T5).
struct LostClock;
impl Clock for LostClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        20_000_000
    }
}

/// Харнесс потерянной сессии: строка In Progress с дев-сессией в ячейке,
/// настраиваемые комменты, мок исполнителя и часы.
fn lost_usecase(
    comments: Vec<CommentRef>,
    sessions: FakeSessions,
    clock: Arc<dyn Clock>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>) {
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![dev_task(16, "ses_dev_16")]),
        log: Mutex::default(),
        comments,
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs,
        clock,
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    (u, board, sessions)
}

/// Слепок «сессия в списке исполнителя» (десинк-класс: доставка 404 при
/// живом списке). Пустые agent/directory — вне раскладки гарда спавна.
fn listed_sighting(sessions: &FakeSessions, id: &str) {
    sessions.live.lock().unwrap().push(LiveSighting {
        id: id.into(),
        agent: String::new(),
        directory: String::new(),
        outcome: String::new(),
        updated_ms: 0,
        total_tokens: 0,
    });
}

/// Свежий foreign-коммент: wakeup-путь пытается доставить его каждый тик
/// (seen не пишется при отклонённой доставке — ретрай бесконечен).
fn foreign_comment() -> Vec<CommentRef> {
    vec![CommentRef {
        id: "c1".into(),
        created_ms: 1999,
        body: "чужой коммент: wakeup доставит".into(),
    }]
}

fn parked(board: &FakeBoard) -> bool {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("NeedsAttention"))
}

/// Часы матрицы: фаза «пик / после окна» (тест переключает между тиками —
/// «время вышло из окна») + монотонный now_ms с шагом 16 мин: реальный
/// тик ≥ минута, шаг переступает кулдаун спавна 15 мин (`SPAWN_COOLDOWN_MS`).
struct MatrixClock {
    in_peak: AtomicBool,
    now_ms: Mutex<u64>,
}

impl MatrixClock {
    fn new() -> Self {
        Self {
            in_peak: AtomicBool::new(true),
            now_ms: Mutex::new(2000),
        }
    }
}

impl Clock for MatrixClock {
    fn utc_minute(&self) -> UtcMinute {
        if self.in_peak.load(Ordering::SeqCst) {
            // будни, внутри окна 360–600 (peak_plan)
            UtcMinute {
                minute_of_day: 400,
                weekday: 3,
            }
        } else {
            // будни, окно кончилось — гейт оценивается временем тика
            UtcMinute {
                minute_of_day: 700,
                weekday: 3,
            }
        }
    }
    fn now_ms(&self) -> u64 {
        let mut t = self.now_ms.lock().unwrap();
        let now = *t;
        *t += 16 * 60_000;
        now
    }
}

/// Юзкейс матрицы: фейки портов + MatrixClock (в пике). Часы возвращаются
/// тесту для переключения фазы между тиками.
fn matrix_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    state: Arc<MemState>,
    idle_reply: bool,
) -> (
    TickUseCase,
    Arc<FakeBoard>,
    Arc<FakeSessions>,
    Arc<FakePrs>,
    Arc<MatrixClock>,
) {
    let clock = Arc::new(MatrixClock::new());
    let (u, board, sessions, prs) = fixture_usecase_with_models(
        rows,
        comments,
        state,
        clock.clone(),
        FakeSessions {
            idle_reply,
            ..FakeSessions::new()
        },
        glm_models(),
    );
    (u, board, sessions, prs, clock)
}

fn medium_design(n: u64) -> Task {
    let mut t = task(n, Status::Design);
    t.set_priority(Priority::Medium);
    t
}

fn high_design(n: u64) -> Task {
    let mut t = task(n, Status::Design);
    t.set_priority(Priority::High);
    t
}

/// План на две доски с настраиваемым капом (#1586). B1 — первая доска
/// конфига, B2 — поздняя: до фикса обход шёл досками по очереди.
fn order_plan(mode: Mode, cup: usize) -> TickPlan {
    let mut p = two_board_plan(mode);
    p.policy.cup = cup;
    p
}

/// Строка с ячейкой стадии: поля несут и строка, и issue_fields.
/// Причина дублирования: enrichment подменяет поля строки результатом
/// issue_fields целиком — ячейка, лежащая только в строке, у stage-строк
/// теста стирается (apply_fields, tick.rs).
fn staged_row(n: u64, status: Status, slot: Slot, session: &str) -> (Task, TaskFields) {
    let mut t = task(n, status);
    let mut f = TaskFields::default();
    f.set_session(slot, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f.clone());
    (t, f)
}

/// Строка без ячейки (новый кандидат или продолжение по фасетке статуса).
fn fresh_row(n: u64, status: Status) -> (Task, TaskFields) {
    let t = task(n, status);
    (t, TaskFields::default())
}

fn order_board(
    b1: Vec<Task>,
    b2: Vec<Task>,
    fields: std::collections::HashMap<u64, TaskFields>,
    comments: std::collections::HashMap<u64, Vec<CommentRef>>,
) -> Arc<FakeMultiBoard> {
    Arc::new(FakeMultiBoard {
        boards: vec![("B1".into(), b1), ("B2".into(), b2)],
        fail_reads: vec![],
        log: Mutex::default(),
        fields,
        comments,
    })
}

/// Клок с далёким now_ms — сталл-сценарии: тишина считается
/// activity_ms - now_ms, порог мягкого пинга 15 мин.
struct StallClock;
impl Clock for StallClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        100_000_000
    }
}

/// #1619: обе волны аналитики знают про owner_answer — у них свои промпты,
/// мимо spawn_prompt; без клаузы ответ через чат снова упрётся в гард.
#[test]
fn analyst_wave_prompts_teach_owner_answer() {
    let task = Task::new(9, "t".into(), Status::Analys);
    let prompts = [
        (
            "analyst",
            crate::pipeline::analyst::analyst_prompt("p", &[&task]),
        ),
        (
            "analyst-reviewer",
            crate::pipeline::analyst_review::analyst_review_prompt("p", &[&task]),
        ),
    ];
    for (name, prompt) in prompts {
        assert!(
            prompt.contains("owner_answer"),
            "{name}: клауза #1619 потеряна: {prompt}"
        );
        assert!(
            prompt.contains("verbatim"),
            "{name}: ответ должен быть дословным: {prompt}"
        );
    }
}

/// Хелпер тестов канала вердикта (#1837): writer с борд-фикстурой в
/// from-статусе (FakeBoard.set_status строку не мутирует — на каждый
/// переход свежий носитель) и общим state цепочки.
fn verdict_chain_writer(
    state: &Arc<MemState>,
    n: u64,
    from: Status,
) -> crate::tasks::write::TaskWriteUseCase {
    crate::tasks::write::TaskWriteUseCase {
        board: board_with_rows(vec![task(n, from)]),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    }
}

/// Посев серии раундов + last_seen тика — через порт TickStateStore,
/// без белого ящика в раскладке MemState.
fn seed_review_series(state: &Arc<MemState>, n: u64, rounds: u32, last_seen: Status) {
    use crate::ports::TickStateStore as _;
    state.set_review_rounds("B", n, rounds);
    state.set_last_seen_status("B", n, last_seen);
}

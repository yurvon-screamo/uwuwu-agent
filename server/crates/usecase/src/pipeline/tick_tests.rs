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

mod automerge;
mod compaction;
mod cup;
mod degraded;
mod fixtures;
mod kit;
mod limit;
mod lost;
mod pass_analyst;
mod pass_compact;
mod pass_dreamer;
mod pass_reviewer;
mod peak;
mod reentry;
mod rounds;
mod run;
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

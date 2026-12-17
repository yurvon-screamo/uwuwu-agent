//! Харнесы тика: доски, сессии, часы и пробы общих сценариев (#1864).

use crate::error::UsecaseResult;
use crate::pipeline::tick::TickUseCase;
use crate::ports::{
    AgentSessionGateway, Clock, CommentRef, PrState, QuotaProbe, TaskBoardRepo, TickStateStore,
};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use uwuwu_domain::{BranchName, PrUrl, Slot, Status, Task, TaskFields, UtcMinute};

use super::fixtures::*;
use super::kit::*;

/// Гейтвей с N busy-сессиями union-скана — харнес held_cup-пинов
/// сайдкаров (#1313): dreamer/analyst/analyst_review решают по busy.
/// Непустой outcome делает последнего филлера idle-кандидатом дримера: busy не кандидат (#2150).
pub(crate) fn gateway_with_busy_sessions(
    count: usize,
    outcome: &str,
) -> Arc<dyn AgentSessionGateway> {
    let sessions = FakeSessions::new();
    {
        let mut extra = sessions.extra.lock().unwrap();
        for i in 0..count {
            extra.push(crate::ports::SessionInfo {
                id: format!("ses_fill_{i}"),
                parent_id: None,
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: outcome.to_string(),
                total_tokens: 100,
                busy: i + 1 < count || outcome.is_empty(),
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    })
}

/// Чистый state тика для сайдкар-пинов.
pub(crate) fn empty_tick_state() -> Arc<dyn TickStateStore> {
    Arc::new(MemState(Mutex::default()))
}

/// Юзкейс будильника: настраиваемые комменты, активность и idle-фаза хода
/// (сценарии self-эха #1204).
pub(super) fn wake_usecase(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(fake_sessions(activity_ms, idle_reply));
    (
        tick_over(board, sessions.clone(), state.clone()),
        sessions,
        state,
    )
}

/// Тик над уже собранной доской: строки меняются между тиками
/// (гард пары классов #1933 — точка вставки и повтор).
pub(super) fn tick_over(
    board: Arc<FakeBoard>,
    sessions: Arc<FakeSessions>,
    state: Arc<MemState>,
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
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock: Arc::new(FixedClock),
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    }
}

/// Фейк сессий с настройками будильника (общий для харнесов, #1933).
pub(super) fn fake_sessions(activity_ms: Option<u64>, idle_reply: bool) -> FakeSessions {
    FakeSessions {
        switched: Mutex::default(),
        agent_pin_fails: AtomicBool::new(false),
        prompts: Mutex::default(),
        spawned: Mutex::default(),
        activity_ms,
        compacted_activity_ms: AtomicU64::new(0),
        dead_sessions: Mutex::default(),
        list_fails: false,
        idle_reply,
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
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
        background_busy_by_session: Mutex::default(),
        assistant_reply: Mutex::default(),
    }
}

pub(super) fn review_window_comments() -> Vec<CommentRef> {
    // литерал окна «вердикт опубликован → статус переведён» (#1533),
    // общий для обеих фаз репродукции
    vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old-seen".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            created_ms: 3000,
            database_id: None,
            body: "request_changes ревьювера".into(),
        },
    ]
}

/// Честная лента для comment-верификации (#1331): пост попадает в
/// контрольное чтение; прочие носители — пусто.
#[derive(Default)]
pub(super) struct CommentBoard {
    pub(super) comments: Mutex<Vec<CommentRef>>,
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
        _f: Option<&str>,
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
    async fn post_comment(
        &self,
        _n: u64,
        body: &str,
    ) -> UsecaseResult<crate::ports::PostedComment> {
        let mut c = self.comments.lock().unwrap();
        let id = format!("fakec-{}", c.len() + 1);
        c.push(CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: id.clone(),
            created_ms: 0,
            database_id: None,
            body: body.to_string(),
        });
        Ok(crate::ports::PostedComment {
            node_id: id,
            ..Default::default()
        })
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
            statement: String::new(),
            result: String::new(),
            comments: vec![],
            comments_total: None,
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
pub(super) fn carrier(t: &mut Task, n: u64, with_pr: bool) {
    let mut f = TaskFields::default();
    f.set_branch(BranchName::parse(&format!("work/task-{n}")).unwrap());
    if with_pr {
        f.open_pr(PrUrl::parse(&format!("https://github.com/a/c/pull/{n}")).unwrap())
            .unwrap();
    }
    t.apply_fields(f);
    t.set_automerge(true);
}

/// Сталл-сцена с пробой квоты: In Progress-строка с дев-сессией в глубокой
/// тишине и раундом пингов, заработанным текущим процессом.
pub(super) fn quota_stall_usecase(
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
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
            probes: Mutex::default(),
        }),
        clock: Arc::new(BigClock),
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: NOW - 50 * 60_000,
        peak_continued_sessions: Default::default(),
        quota,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    }
}

pub(super) fn quota_stall_fixture(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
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

// —— Гейт незавершённой компакции (#1857) ——

/// Компакция-сталл-сцена: строка в глубокой тишине с раундом пингов,
/// свежайшая запись журнала сессии — running-компакция (нативный
/// compact в полёте, инцидент вечера 30.11). `compaction_ms` — маркер
/// (None — маркера нет), `quota` — проба лимитного гейта.
pub(super) fn compaction_stall_fixture(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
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
pub(super) fn jobs_stall_fixture(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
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

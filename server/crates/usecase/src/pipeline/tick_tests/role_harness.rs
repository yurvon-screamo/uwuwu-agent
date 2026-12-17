//! Харнесы волн аналитика, ревьювера и дримера (#1864).

use crate::error::UsecaseResult;
use crate::pipeline::tick::{BoardPlan, Mode, TickPlan, TickUseCase};
use crate::ports::{
    AgentSessionGateway, Clock, CommentRef, Liveness, PrState, SessionSpec, TaskBoardRepo,
};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uwuwu_domain::{PeakWindow, Priority, Slot, SpawnPolicy, Status, Task, TaskFields, UtcMinute};

use super::fixtures::*;
use super::harness::board_with_rows;
use super::kit::*;
use crate::pipeline::analyst::{AnalystBoard, AnalystUseCase};
use crate::pipeline::analyst_review::AnalystReviewUseCase;
use crate::pipeline::dreamer::DreamerUseCase;

// ===== Аналитика (#1135): волновой сайдкар + парный ревьювер =====

pub(super) fn analyst_board() -> AnalystBoard {
    AnalystBoard {
        project: "p".into(),
        board: "B".into(),
        checkout: "/tmp/checkout".into(),
    }
}

pub(super) fn analyst_uc(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
) -> (AnalystUseCase, Arc<FakeBoard>) {
    analyst_uc_with_cup(rows, state, sessions, 7)
}

pub(super) fn review_uc(
    rows: Vec<Task>,
    state: Arc<MemState>,
    sessions: Arc<dyn AgentSessionGateway>,
) -> (AnalystReviewUseCase, Arc<FakeBoard>) {
    review_uc_with_cup(rows, state, sessions, 7)
}

pub(super) fn analyst_uc_with_cup(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let u = AnalystUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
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
pub(super) fn review_uc_with_cup(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let u = AnalystReviewUseCase {
        board: board.clone(),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(FixedClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup,
        compact: None,
    };
    (u, board.clone())
}

/// Прогон тика аналитики с предзаряженным стейтом: возвращает стейт
/// после тика (сценарии сброса/чистки гвардов).
pub(super) async fn analyst_tick_precharged(
    inner: MemStateInner,
    rows: Vec<Task>,
) -> Arc<MemState> {
    let state = Arc::new(MemState(Mutex::new(inner)));
    let sessions = Arc::new(FakeSessions::new());
    let (u, _) = analyst_uc(rows, state.clone(), sessions);
    u.tick().await.unwrap();
    state
}

pub(super) fn titled(n: u64, title: &str, status: Status) -> Task {
    Task::new(n, title.into(), status)
}

pub(super) fn fake_session(
    id: &str,
    agent: &str,
    outcome: &str,
    tokens: u64,
    busy: bool,
) -> crate::ports::SessionInfo {
    crate::ports::SessionInfo {
        id: id.into(),
        parent_id: None,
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
pub(super) const DREAM_NOW: u64 = 100_000_000;

// ---- revival/wakeup контур (#1306, инвариант 1:1 — ADR-005) ----

/// DreamerUseCase с локальными часами (now = DREAM_NOW) и канон-моделями.
pub(super) fn dreamer_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    cup: usize,
) -> DreamerUseCase {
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
    use crate::ports::TickStateStore as _;
    // Тестовый контур сеянный по умолчанию (#2320): без этого первый
    // тик ушёл бы в seed вместо спавна; seed-тесты сбрасывают флаг явно.
    state.mark_dreamer_sessions_seeded();
    DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock: Arc::new(DreamClock),
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup,
        peak: PeakWindow::default(),
        tasks: None,
    }
}

/// Кандидат-источник: дримлен в T1, дополнен в T2 > T1, idle ≥ 30 мин.
pub(super) fn revived_target() -> crate::ports::SessionInfo {
    crate::ports::SessionInfo {
        updated_ms: DREAM_NOW - 31 * 60_000,
        ..fake_session("ses_target", "developer", "succeeded", 700, false)
    }
}

/// Билдер аналитика с компакт-политикой (#1607, срез 4): часы и политика
/// задаются явно — проход проверяется изолированно от волн (пустая доска).
pub(super) fn analyst_compact_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    clock: Arc<dyn Clock>,
    policy: Option<crate::compact::CompactPolicy>,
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
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        }),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock,
        models: Arc::new(crate::spawn_models::models_fixture()),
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
pub(super) fn review_compact_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    clock: Arc<dyn Clock>,
    policy: Option<crate::compact::CompactPolicy>,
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
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        }),
        boards: vec![analyst_board()],
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state,
        clock,
        models: Arc::new(crate::spawn_models::models_fixture()),
        cup,
        compact: policy,
    }
}

/// Политика прохода тестов: те же числа, что в живом конфиге — idle 4ч,
/// доля 62%, коулдаун 1ч (санкция владельца 25.11 в #1607).
pub(super) fn compact_policy_1607() -> crate::compact::CompactPolicy {
    crate::compact::CompactPolicy {
        idle_ms: 240 * 60_000,
        min_context_pct: 62.0,
        cooldown_ms: 60 * 60_000,
    }
}

/// Часы внутри пик-окна и с большим now_ms: idle-порог компакта
/// подтверждён, но запуск хода должен быть отложен окном.
pub(super) struct PeakCompactClock;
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
pub(super) async fn analyst_pair_after_tick(
    preload: (Status, u32),
    row_status: Status,
) -> (Status, u32) {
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

// ===== Дельта ревью PR #343: charge-after-spawn, гвард ревью-контура, мультиборд =====

/// Гейтвей с падающим create_session (сбой спавна).
pub(super) struct FailingCreate;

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
pub(super) struct FakeMultiBoard {
    pub(super) boards: Vec<(String, Vec<Task>)>,

    /// доски, чтение которых падает (кейс prune при частичном сбое)
    pub(super) fail_reads: Vec<String>,
    pub(super) log: Mutex<Vec<String>>,

    /// поля строк для enrichment (#1586): issue_fields возвращает
    /// сохранённое — apply_fields при enrichment не стирает ячейки стадий
    pub(super) fields: std::collections::HashMap<u64, uwuwu_domain::TaskFields>,

    /// хвост комментов по номерам строк (wakeup-сценарии #1586)
    pub(super) comments: std::collections::HashMap<u64, Vec<CommentRef>>,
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
        _f: Option<&str>,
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
    async fn post_comment(
        &self,
        n: u64,
        _body: &str,
    ) -> UsecaseResult<crate::ports::PostedComment> {
        self.log.lock().unwrap().push(format!("comment#{n}"));
        Ok(crate::ports::PostedComment {
            node_id: format!("multi-comment#{n}"),
            ..Default::default()
        })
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
            statement: String::new(),
            result: String::new(),
            comments: vec![],
            comments_total: None,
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
pub(super) struct FakeFields;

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
pub(super) struct CloseBoard {
    pub(super) boards: Vec<(String, Vec<u64>)>,
    pub(super) log: Mutex<Vec<String>>,
    /// Low тест-ревью #2497: нечитаемость — явный флаг доски, а не
    /// магический номер строки: `read_issue` падает для каждой строки.
    pub(super) unreadable: bool,
}

impl CloseBoard {
    pub(super) fn board_of(&self, board: &str) -> UsecaseResult<&Vec<u64>> {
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
        _f: Option<&str>,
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
    async fn post_comment(&self, _: u64, _: &str) -> UsecaseResult<crate::ports::PostedComment> {
        Ok(crate::ports::PostedComment::default())
    }
    async fn close_issue(&self, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, _: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(vec![])
    }
    async fn read_issue(&self, _: &str, n: u64) -> UsecaseResult<crate::ports::IssueView> {
        // Гард молчаливого закрытия (#2497) читает строку одним
        // read_issue: строка №1 несёт результат (легальный финиш),
        // остальные — пустую тройку PR/Branch/результат; доска с
        // флагом unreadable — нечитаемый носитель (Low тест-ревью
        // #2497: молчаливый путь на нечитаемой строке отказывает
        // громко, явные отклонения чтения не платят).
        if self.unreadable {
            return Err(crate::error::UsecaseError::Board(
                "носитель недоступен (CloseBoard unreadable)".into(),
            ));
        }
        Ok(crate::ports::IssueView {
            task: Task::new(n, format!("строка {n}"), Status::Todo),
            body: String::new(),
            statement: String::new(),
            result: if n == 1 {
                "готово".to_string()
            } else {
                String::new()
            },
            comments: vec![],
            comments_total: None,
        })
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

// ===== Гард «одна живая сессия на строку» + зачистка спавн-путей (#1163) =====

/// Часы с большим now_ms — сценарий протухшего следа (зомби-страховка).
pub(super) struct LateClock;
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

pub(super) fn tick_with_clock(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
        head_sha: Mutex::default(),
        probe_fails: AtomicBool::new(false),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: prs.clone(),
        clock,
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    };
    (u, board, sessions, prs)
}

// ---- преемпшен CUP: понижение приоритета отдаёт слот (#1259) ----

/// Активная строка с привязанной dev-сессией (busy-актив при
/// idle_reply=false).
pub(super) fn row_with_session(n: u64, session: &str, priority: Priority) -> Task {
    let mut t = task(n, Status::InProgress);
    t.set_priority(priority);
    let mut f = TaskFields::default();
    f.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// Живая busy-сессия исполнителя (union-скан #1231: outcome пуст, ход в
/// полёте — busy держит кап).
pub(super) fn live_busy(sessions: &Arc<FakeSessions>, id: &str) {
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

// ---- преемпшен × луп-гвард: гашение не смерть (#1412) ----

/// Полная метка busy-хвоста исполнителя (union-скан тика).
pub(super) fn busy_exactly(sessions: &FakeSessions, ids: &[String]) {
    *sessions.busy_ids.lock().unwrap() = ids.to_vec();
}

/// Погасить сессию в db-смысле: после delete исполнителя serve 404-ит
/// GET сессии (liveness Dead), сессия не в списке (second source чист).
pub(super) fn mark_dead(sessions: &FakeSessions, id: &str) {
    sessions.dead_sessions.lock().unwrap().push(id.into());
}

/// Ячейка жертвы по доске (Mutex rows — фидельность hub).
pub(super) fn victim_cell(board: &FakeBoard) -> Option<String> {
    let rows = board.rows.lock().unwrap();
    rows.iter()
        .find(|t| t.number() == 1)
        .and_then(|t| t.session_of(Slot::Dev))
        .map(|s| s.to_string())
}

/// Доска между тиками: гашение сняло ячейку, спавн вернул (как hub).
pub(super) fn set_row_cell(board: &FakeBoard, n: u64, slot: Slot, s: Option<&str>) {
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

pub(super) fn set_victim_cell(board: &FakeBoard, s: Option<&str>) {
    set_row_cell(board, 1, Slot::Dev, s);
}

/// Движущиеся часы (#1412): now_ms растёт с каждым тиком (шаг 20 мин —
/// больше кулдауна спавна), utc_minute фиксирован вне пик-окна — кулдаун
/// не стопорит возвраты жертвы, пик-окно не вмешивается.
pub(super) struct AdvancingClock(pub(super) std::sync::Mutex<u64>);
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

// ===== Изоляция фейла чтения доски (#1503) =====

/// Тик-юзкейс на мультиборде (#1503): per-board read_board (fail_reads).
pub(super) fn multi_board_usecase(board: Arc<FakeMultiBoard>) -> TickUseCase {
    multi_board_usecase_with(
        board,
        Arc::new(FakeSessions::new()),
        Arc::new(MemState(Mutex::default())),
    )
}

/// Вариант с хэндлами сессий и state — wakeup/порядок-сценарии (#1586)
/// управляют фейками и пресетят last_seen_status.
pub(super) fn multi_board_usecase_with(
    board: Arc<FakeMultiBoard>,
    sessions: Arc<FakeSessions>,
    state: Arc<MemState>,
) -> TickUseCase {
    multi_board_usecase_with_clock(board, sessions, state, Arc::new(FixedClock))
}

/// Вариант с настраиваемым клоком: сталл-сценарии считают тишину от
/// now_ms клока, фиксированные 2000 мс FixedClock мягкий порог
/// (15 мин) не проходят.
pub(super) fn multi_board_usecase_with_clock(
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
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        }),
        clock,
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

/// План на две доски (#1503): B1 — здоровая, B2 — падающая в сценарии.
pub(super) fn two_board_plan(mode: Mode) -> TickPlan {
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
                master_ci_applies: false,
            },
            BoardPlan {
                project: "p2".into(),
                board: "B2".into(),
                repo: "a/c".into(),
                checkout: "/tmp/c2".into(),
                env_root: "/tmp/env".into(),
                master_ci_applies: false,
            },
        ],
    }
}

// ===== Dead-session доставка: маршрутизация потери сессии (#1288) =====

/// Часы с большим now_ms — тишина сессии ≥ сталл-порогов (сталл-ветка T5).
pub(super) struct LostClock;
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
pub(super) fn lost_usecase(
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
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
        head_sha: Mutex::default(),
        probe_fails: AtomicBool::new(false),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs,
        clock,
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
    };
    (u, board, sessions)
}

/// Слепок «сессия в списке исполнителя» (десинк-класс: доставка 404 при
/// живом списке). Пустые agent/directory — вне раскладки гарда спавна.
pub(super) fn listed_sighting(sessions: &FakeSessions, id: &str) {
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
pub(super) fn foreign_comment() -> Vec<CommentRef> {
    vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "c1".into(),
        created_ms: 1999,
        database_id: None,
        body: "чужой коммент: wakeup доставит".into(),
    }]
}

pub(super) fn parked(board: &FakeBoard) -> bool {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("NeedsAttention"))
}

// ——— Матрица e2e-семантики «peak × ребут × приоритеты» (#1310) ———
// Сценарий владельца (18.11): пик-окно, ребут ноды и приоритеты сходятся
// в одном контуре — конвейер переживает комбинацию без потери отложенных
// спавнов и без ложных сталлов. Якоря семантики: Design Spec UC-05,
// AGENTS peak-клауза, ADR-034/044/101/107, #1300, #1259. Факт кода
// (ревизия развилки V4): deferred-носителя нет — гейт пересчитывается
// временем каждого тика; персистентный TickStateStore deferred не держит.

/// Часы матрицы: фаза «пик / после окна» (тест переключает между тиками —
/// «время вышло из окна») + монотонный now_ms с шагом 16 мин: реальный
/// тик ≥ минута, шаг переступает кулдаун спавна 15 мин (`crate::runtime_values::spawn_cooldown_ms()`).
pub(super) struct MatrixClock {
    pub(super) in_peak: AtomicBool,
    pub(super) now_ms: Mutex<u64>,
}

impl MatrixClock {
    pub(super) fn new() -> Self {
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
pub(super) fn matrix_usecase(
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

pub(super) fn medium_design(n: u64) -> Task {
    let mut t = task(n, Status::Design);
    t.set_priority(Priority::Medium);
    t
}

pub(super) fn high_design(n: u64) -> Task {
    let mut t = task(n, Status::Design);
    t.set_priority(Priority::High);
    t
}

// =========================================================================
// Порядок кандидатов тика «продолжение начатой > новый кандидат» (#1586)
// =========================================================================

/// План на две доски с настраиваемым капом (#1586). B1 — первая доска
/// конфига, B2 — поздняя: до фикса обход шёл досками по очереди.
pub(super) fn order_plan(mode: Mode, cup: usize) -> TickPlan {
    let mut p = two_board_plan(mode);
    p.policy.cup = cup;
    p
}

/// Строка с ячейкой стадии: поля несут и строка, и issue_fields.
/// Причина дублирования: enrichment подменяет поля строки результатом
/// issue_fields целиком — ячейка, лежащая только в строке, у stage-строк
/// теста стирается (apply_fields, tick.rs).
pub(super) fn staged_row(n: u64, status: Status, slot: Slot, session: &str) -> (Task, TaskFields) {
    let mut t = task(n, status);
    let mut f = TaskFields::default();
    f.set_session(slot, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f.clone());
    (t, f)
}

/// Строка без ячейки (новый кандидат или продолжение по фасетке статуса).
pub(super) fn fresh_row(n: u64, status: Status) -> (Task, TaskFields) {
    let t = task(n, status);
    (t, TaskFields::default())
}

pub(super) fn order_board(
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
pub(super) struct StallClock;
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
pub(super) fn verdict_chain_writer(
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
pub(super) fn seed_review_series(state: &Arc<MemState>, n: u64, rounds: u32, last_seen: Status) {
    use crate::ports::TickStateStore as _;
    state.set_review_rounds("B", n, rounds);
    state.set_last_seen_status("B", n, last_seen);
}

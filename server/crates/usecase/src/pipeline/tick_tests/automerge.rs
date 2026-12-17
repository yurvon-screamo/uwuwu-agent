//! Автомерж строк: PR-ячейки, зелёный CI, конфликты, отказ пробы.

use super::*;
use crate::error::UsecaseError;
use crate::ports::{PrGateway, PrProbe, PrState};
use async_trait::async_trait;

/// Проба, которая всегда отказывает (#2212; инстанс origa#2052 — `pr["id"]`
/// вместо `node_id` давал Err на каждом открытом PR при зелёных тестах).
struct FailingProbe {
    error: String,
    /// Класс отказа (#2466): Pr — definitive (bounce), PrTransient —
    /// инфраструктурный (эпизодная публикация без bounce).
    transient: bool,
}

#[async_trait]
impl PrGateway for FailingProbe {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        Err(if self.transient {
            UsecaseError::PrTransient(self.error.clone())
        } else {
            UsecaseError::Pr(self.error.clone())
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        unreachable!("проба отказала — merge-API не зовётся")
    }
}

/// Тик Review-строки с пробой, отдающей Err. `comments` — лента, которую
/// доска отдаёт на следующем тике (моделирует read-after-write хаба).
fn probe_failing_usecase(
    number: u64,
    error: &str,
    comments: Vec<CommentRef>,
) -> (TickUseCase, Arc<FakeBoard>) {
    probe_failing_usecase_class(number, error, comments, false)
}

/// Тик Review-строки с инфраструктурно отказывающей пробой
/// (PrTransient, #2466): выходной класс вынесен параметром конструктора
/// ниже — здесь только transient-колесо.
fn probe_transient_usecase(
    number: u64,
    error: &str,
    comments: Vec<CommentRef>,
) -> (TickUseCase, Arc<FakeBoard>) {
    probe_failing_usecase_class(number, error, comments, true)
}

fn probe_failing_usecase_class(
    number: u64,
    error: &str,
    comments: Vec<CommentRef>,
    transient: bool,
) -> (TickUseCase, Arc<FakeBoard>) {
    let mut task = task(number, Status::UserReview);
    carrier(&mut task, number, true);
    let board = Arc::new(FakeBoard {
        rows: vec![task].into(),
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
    let sessions: Arc<dyn crate::ports::AgentSessionGateway> = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs: Arc::new(FailingProbe {
            error: error.to_string(),
            transient,
        }),
        clock: Arc::new(FixedClock),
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
    (u, board)
}

const CORE_42: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 15:05 UTC (in ~42 min) — wait or defer the turn";
const CORE_40: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 15:05 UTC (in ~40 min) — wait or defer the turn";
const CORE_NEW_RESET: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 16:05 UTC (in ~40 min) — wait or defer the turn";
const SECONDARY_300: &str =
    "GitHub rate limit (secondary): Retry-After 300s — back off, do not hammer retries";
const SECONDARY_240: &str =
    "GitHub rate limit (secondary): Retry-After 240s — back off, do not hammer retries";

/// Переключаемый пробник (#2382, восстановлен #2466): Fail — PrTransient
/// (инфраструктурный класс), либо успешная проба Pending/Merged для
/// мульти-тик сценариев эпизода (успех между отказами, смена причины).
enum ProbeMode {
    Fail(String),
    Pending,
    Merged,
}

struct SwitchableProbe {
    mode: Mutex<ProbeMode>,
}

#[async_trait]
impl PrGateway for SwitchableProbe {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        match &*self.mode.lock().unwrap() {
            ProbeMode::Fail(error) => Err(UsecaseError::PrTransient(error.clone())),
            ProbeMode::Pending => Ok(PrProbe {
                state: PrState::Pending,
                url: None,
                head_sha: None,
            }),
            ProbeMode::Merged => Ok(PrProbe {
                state: PrState::Merged,
                url: None,
                head_sha: None,
            }),
        }
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        unreachable!("сценарий ProbeMode не мержит")
    }
}

fn switchable_probe_usecase(
    number: u64,
    comments: Vec<CommentRef>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<SwitchableProbe>) {
    let mut task = task(number, Status::UserReview);
    carrier(&mut task, number, true);
    let board = Arc::new(FakeBoard {
        rows: vec![task].into(),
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
    let probe = Arc::new(SwitchableProbe {
        mode: Mutex::new(ProbeMode::Fail(CORE_42.to_string())),
    });
    let sessions: Arc<dyn crate::ports::AgentSessionGateway> = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs: probe.clone(),
        clock: Arc::new(FixedClock),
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
    (u, board, probe)
}

pub(super) fn comment_posts(board: &FakeBoard, number: u64) -> usize {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with(&format!("comment#{number}=")))
        .count()
}

fn seeded_comment(number: u64, error: &str) -> CommentRef {
    CommentRef {
        id: format!("c-automerge-{number}"),
        created_ms: 2,
        database_id: None,
        body: TickUseCase::automerge_probe_failure_comment(error),
        actor_kind: "system".to_string(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
    }
}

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
            ci_verified: true,
            base_fresh: true,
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
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Closed {
            head_ref: Some("work/task-83".into()),
        },
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 1);
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#83=InProgress")),
        "{log:?}"
    );
}

#[tokio::test]
async fn automerge_closed_foreign_head_terminal_one_episode_comment() {
    // #2613 вариант В (инстанс origa#2565): PR-ячейка — закрытый целевой
    // PR с головой не ветки строки: строка остаётся в Review, bounce нет,
    // ровно один эпизодный комментарий, второй тик молчит.
    let mut t = task(112, Status::UserReview);
    carrier(&mut t, 112, true);
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Closed {
            head_ref: Some("work/task-409".into()),
        },
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "чужой head.ref — не bounce (#2613)"
    );
    assert_eq!(comment_posts(&board, 112), 1, "один след на эпизод");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.contains("status#112")),
            "строка остаётся в Review: {log:?}"
        );
        assert!(
            log.iter().any(|l| l.starts_with("comment#112=")
                && l.contains("https://github.com/a/c/pull/112")
                && l.contains("work/task-409")
                && l.contains("work/task-112")),
            "комментарий называет URL ячейки, голову PR и ветку строки: {log:?}"
        );
    }
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(
        comment_posts(&board, 112),
        1,
        "второй тик коммента не добавляет"
    );
}

#[tokio::test]
async fn automerge_closed_unknown_head_terminal() {
    // #2613, пин границы владельца: head_ref неизвестен (None) при заданной
    // ветке строки — терминально, не возврат к старому bounce.
    let mut t = task(113, Status::UserReview);
    carrier(&mut t, 113, true);
    let (u, board, _, _) = usecase(vec![t], PrState::Closed { head_ref: None });
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "None head.ref — не bounce (#2613)"
    );
    assert_eq!(comment_posts(&board, 113), 1);
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#113")),
        "строка остаётся в Review: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#113=")
            && l.contains("неизвестна")
            && l.contains("work/task-113")),
        "комментарий честно называет неизвестную голову: {log:?}"
    );
}

#[tokio::test]
async fn automerge_closed_without_branch_terminal() {
    // #2613, пин границы владельца: заданный head.ref при пустой ветке
    // строки — терминально. Пустая ветка недостижима через кандидата
    // демона (automerge_ready), поэтому пин — прямым вызовом automerge().
    let mut t = task(114, Status::UserReview);
    let mut f = TaskFields::default();
    // Безветочная форма PR-ячейки по домену — Artifact (PR без ветки
    // домен не строит): branch() пуст, pr() задан.
    f.set_artifact(PrUrl::parse("https://github.com/a/c/pull/114").unwrap());
    t.apply_fields(f);
    t.set_automerge(true);
    let (u, board, _, _) = usecase(
        vec![t.clone()],
        PrState::Closed {
            head_ref: Some("work/task-409".into()),
        },
    );
    let mut out = TickOutcome::default();
    u.automerge(&board_plan(), &t, &mut out).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "пустая ветка строки — не bounce (#2613)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#114")),
        "строка остаётся в Review: {log:?}"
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
            ci_verified: true,
            base_fresh: true,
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

/// Гонка мержа (#2440, инстанс #2425): первая проба — зелёный Open,
/// merge-API отвечает 405 «already in progress», перепроба видит
/// `second` — bounce нет, строка остаётся в Review.
/// Параметризация (#2631): `merge_error` — класс отказа merge-API
/// (прежний Pr-текст по умолчанию, чтобы пины #2440/#2613/#2439 не
/// ослабли); `second_error` — отказ самой перепробы.
struct RaceProbe {
    calls: std::sync::atomic::AtomicUsize,
    merges: std::sync::atomic::AtomicUsize,
    second: PrState,
    second_error: Option<UsecaseError>,
    merge_error: UsecaseError,
}

const RACE_405_TEXT: &str = "merge #84: HTTP 405 Method Not Allowed: Merge already in progress";

fn race_probe(second: PrState) -> RaceProbe {
    RaceProbe {
        calls: std::sync::atomic::AtomicUsize::new(0),
        merges: std::sync::atomic::AtomicUsize::new(0),
        second,
        second_error: None,
        merge_error: UsecaseError::Pr(RACE_405_TEXT.into()),
    }
}

/// Та же гонка, но отказ мержа — типизированный класс #2631.
fn race_probe_class(second: PrState) -> RaceProbe {
    RaceProbe {
        merge_error: UsecaseError::PrMergeInProgress(RACE_405_TEXT.into()),
        ..race_probe(second)
    }
}

#[async_trait]
impl PrGateway for RaceProbe {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        let n = self.calls.fetch_add(1, Ordering::Relaxed);
        if n > 0 {
            if let Some(e) = &self.second_error {
                return Err(e.clone());
            }
        }
        let state = if n == 0 {
            PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: true,
                base_fresh: true,
            }
        } else {
            self.second.clone()
        };
        Ok(PrProbe {
            state,
            url: Some("https://github.com/a/c/pull/84".into()),
            head_sha: None,
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        self.merges.fetch_add(1, Ordering::Relaxed);
        Err(self.merge_error.clone())
    }
}

#[tokio::test]
async fn automerge_merge_race_already_merged_no_bounce() {
    // #2440: 405 гонки мержа + перепроба Merged — не bounce, строка в Review.
    let mut t = task(84, Status::UserReview);
    carrier(&mut t, 84, true);
    let board = Arc::new(FakeBoard {
        rows: vec![t].into(),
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
    let sessions: Arc<dyn crate::ports::AgentSessionGateway> = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs: Arc::new(race_probe(PrState::Merged)),
        clock: Arc::new(FixedClock),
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
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0, "гонка мержа — не bounce (#2440)");
    assert_eq!(out.automerge_accepted, 0, "мерж не наш — не accepted");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#84")),
        "статус не тронут: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_reprobe_own_closed_bounces() {
    // #2613 + UC-86 как сегодня: перепроба после отказа мержа — Closed
    // с головой ветки строки: bounce с исходной причиной отказа мержа.
    let (u, board) = usecase_with_prs(
        115,
        Arc::new(race_probe(PrState::Closed {
            head_ref: Some("work/task-115".into()),
        })),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "своя голова в перепробе — bounce (UC-86)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#115=InProgress")),
        "строка отбита в работу: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#115=") && l.contains("merge failed")),
        "исходная причина отказа мержа в bounce-комментарии: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_reprobe_foreign_closed_terminal() {
    // #2613 (явное сужение UC-86): перепроба — Closed с чужой головой:
    // терминально без bounce, один эпизодный комментарий.
    let (u, board) = usecase_with_prs(
        116,
        Arc::new(race_probe(PrState::Closed {
            head_ref: Some("work/task-409".into()),
        })),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "чужая голова в перепробе — не bounce (#2613)"
    );
    assert_eq!(comment_posts(&board, 116), 1, "один след на эпизод");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#116")),
        "строка остаётся в Review: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#116=")
            && l.contains("work/task-409")
            && l.contains("work/task-116")),
        "комментарий называет голову PR и ветку строки: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_reprobe_open_no_bounce() {
    // #2631 (инстанс #2359): класс already-in-progress + перепроба ещё
    // видит PR открытым — строка остаётся в Review без bounce, без
    // второго merge-вызова в тике, один эпизодный след на эпизод;
    // следующим тиком мерж предлагается снова.
    let green_open = PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: true,
        base_fresh: true,
    };
    let probe = Arc::new(race_probe_class(green_open.clone()));
    let prs: Arc<dyn PrGateway> = probe.clone();
    let (u, board) = usecase_with_prs(117, prs);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "класс + перепроба Open — ожидание без bounce (#2631)"
    );
    assert_eq!(out.automerge_accepted, 0, "мерж не наш — не accepted");
    assert_eq!(
        probe.merges.load(Ordering::Relaxed),
        1,
        "второго merge-вызова в тике нет"
    );
    assert_eq!(comment_posts(&board, 117), 1, "один след на эпизод");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.contains("status#117")),
            "строка остаётся в Review: {log:?}"
        );
        assert!(
            log.iter()
                .any(|l| l.starts_with("comment#117=")
                    && l.contains("https://github.com/a/c/pull/84")),
            "след называет PR: {log:?}"
        );
    }
    // Следующий тик: мерж предлагается снова, эпизод тот же — молчим.
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(
        probe.merges.load(Ordering::Relaxed),
        2,
        "следующим тиком мерж предлагается снова"
    );
    assert_eq!(
        comment_posts(&board, 117),
        1,
        "второй тик эпизода коммента не добавляет"
    );
}

#[tokio::test]
async fn automerge_merge_race_reprobe_transient_no_bounce() {
    // #2631, граница 3 плана (прецедент #2466): класс already-in-progress
    // + перепроба отказала PrTransient — состояние PR неизвестно,
    // ожидание без bounce, один эпизодный след.
    let probe = Arc::new(RaceProbe {
        second_error: Some(UsecaseError::PrTransient(
            "probe pulls/84: HTTP 401 Unauthorized".into(),
        )),
        ..race_probe_class(PrState::Pending)
    });
    let prs: Arc<dyn PrGateway> = probe.clone();
    let (u, board) = usecase_with_prs(120, prs);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "класс + transient-перепроба — не bounce (#2631)"
    );
    assert_eq!(comment_posts(&board, 120), 1, "один след на эпизод");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#120")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_class_reprobe_own_closed_bounces() {
    // #2631, таблица диспозиции: класс + перепроба Closed с головой
    // ветки строки — bounce с исходной причиной мержа, как прочие руки.
    let (u, board) = usecase_with_prs(
        118,
        Arc::new(race_probe_class(PrState::Closed {
            head_ref: Some("work/task-118".into()),
        })),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "класс + своя голова Closed — bounce (#2631)"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#118=InProgress")),
        "строка отбита в работу: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#118=")
            && l.contains("merge failed: pr: merge #84: HTTP 405")),
        "исходная причина отказа мержа (Display класса = прежний Pr): {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_class_reprobe_merged_no_bounce() {
    // #2631, таблица диспозиции: класс + перепроба Merged — терминально
    // без bounce (рука гонки #2440 идёт до классовой Open-руки).
    let (u, board) = usecase_with_prs(121, Arc::new(race_probe_class(PrState::Merged)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0, "класс + Merged — не bounce");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#121")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_class_reprobe_missing_bounces() {
    // #2631, таблица диспозиции: класс + перепроба Missing — bounce с
    // исходной причиной мержа (класс не превращает отсутствие PR в ожидание).
    let (u, board) = usecase_with_prs(122, Arc::new(race_probe_class(PrState::Missing)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 1, "класс + Missing — bounce");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#122=InProgress")),
        "строка отбита в работу: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#122=")
            && l.contains("merge failed: pr: merge #84: HTTP 405")),
        "исходная причина отказа мержа: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_class_reprobe_other_error_bounces() {
    // #2631, таблица диспозиции: класс + перепроба отказала прочим Err
    // (не PrTransient) — bounce с исходной причиной мержа.
    let probe = Arc::new(RaceProbe {
        second_error: Some(UsecaseError::Pr(
            "probe pulls/84: HTTP 404 Not Found".into(),
        )),
        ..race_probe_class(PrState::Pending)
    });
    let prs: Arc<dyn PrGateway> = probe.clone();
    let (u, board) = usecase_with_prs(123, prs);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "класс + прочая ошибка перепробы — bounce"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#123=InProgress")),
        "строка отбита в работу: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_class_reprobe_open_any_form_no_bounce() {
    // #2631, граница 2 плана: перепроба Open любой формы (конфликт,
    // красный CI, stale-база) под классом — ожидание без bounce на этом
    // тике; форму разложит обычная проба следующего тика.
    let not_green_open = PrState::Open {
        mergeable: false,
        ci_green: false,
        ci_verified: false,
        base_fresh: false,
    };
    let (u, board) = usecase_with_prs(124, Arc::new(race_probe_class(not_green_open)));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "класс + Open любой формы — ожидание без bounce"
    );
    assert_eq!(comment_posts(&board, 124), 1, "один след на эпизод");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#124")),
        "строка остаётся в Review: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_failure_reprobe_open_bounces() {
    // #2631, страж среза 4: обычный Pr-отказ мержа + перепроба Open —
    // bounce с причиной. Мутация «no-bounce на Open для любого Err»
    // обязана краснить именно этот тест: настоящий отказ при живом Open
    // иначе зависнет в Review навсегда.
    let green_open = PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: true,
        base_fresh: true,
    };
    let probe = Arc::new(race_probe(green_open));
    let prs: Arc<dyn PrGateway> = probe.clone();
    let (u, board) = usecase_with_prs(119, prs);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 1,
        "обычный отказ мержа + Open — bounce (#2631 страж)"
    );
    assert_eq!(probe.merges.load(Ordering::Relaxed), 1);
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#119=InProgress")),
        "строка отбита в работу: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#119=") && l.contains("merge failed")),
        "причина отказа мержа в bounce: {log:?}"
    );
}

/// Тик Review-строки с произвольной пробой (пины #2439: Deferred и
/// перепроба гонки через кэш).
pub(super) fn usecase_with_prs(
    number: u64,
    prs: Arc<dyn PrGateway>,
) -> (TickUseCase, Arc<FakeBoard>) {
    let mut t = task(number, Status::UserReview);
    carrier(&mut t, number, true);
    let board = Arc::new(FakeBoard {
        rows: vec![t].into(),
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
    let sessions: Arc<dyn crate::ports::AgentSessionGateway> = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs,
        clock: Arc::new(FixedClock),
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
    (u, board)
}

#[tokio::test]
async fn automerge_deferred_waits_without_bounce() {
    // #2439 NFT-3: квотный Deferred — как Pending: строка ждёт reset
    // в Review, статус и комменты не тронуты, bounce счётчик молчит.
    let (u, board, _, prs) = usecase(
        {
            let mut t = task(90, Status::UserReview);
            carrier(&mut t, 90, true);
            vec![t]
        },
        PrState::Deferred {
            reset_epoch: Some(1_800_000_000),
            retry_after_secs: None,
        },
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0, "Deferred — не bounce (#2439)");
    assert_eq!(out.automerge_accepted, 0);
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "merge-API не зовётся"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.contains("status#90") || l.contains("comment#90=")),
        "статус и лента не тронуты: {log:?}"
    );
}

#[tokio::test]
async fn automerge_merge_race_reprobe_deferred_no_bounce() {
    // #2439: перепроба гонки мержа Deferred — как Pending, не bounce.
    let (u, board) = usecase_with_prs(
        91,
        Arc::new(race_probe(PrState::Deferred {
            reset_epoch: None,
            retry_after_secs: Some(300),
        })),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0, "гонка + Deferred — не bounce");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#91")),
        "статус не тронут: {log:?}"
    );
}

#[tokio::test]
async fn automerge_cached_merge_race_reprobe_is_fresh() {
    // #2439 Common-1: сквозь CachedPrGateway перепроба #2440 после
    // отказа мержа обязана дойти до фейка (Merged), а не получить
    // до-мержевый кэш Open — иначе bounce по ложному «merge failed».
    let inner = Arc::new(race_probe(PrState::Merged));
    let cached = Arc::new(crate::CachedPrGateway::new(inner));
    let (u, board) = usecase_with_prs(92, cached);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "свежая перепроба Merged — не bounce"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("status#92")),
        "статус не тронут: {log:?}"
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
            ci_verified: true,
            base_fresh: true,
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
            ci_verified: true,
            base_fresh: true,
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
async fn automerge_stale_base_bounces_without_merge() {
    // #2189: зелёный CI считался на merge-рефе с базой на момент рана, а
    // master с тех пор ушёл. Текстового конфликта нет, но checked-сочетания
    // «голова + текущий master» не существует — мерж по устаревшему снимку
    // недопустим, строка уходит в работу обновлять ветку
    let mut t = task(12, Status::UserReview);
    carrier(&mut t, 12, true);
    let (u, board, _, prs) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: false,
        },
    );
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/12".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_accepted, 0, "мерж по устаревшему merge-рефу");
    assert_eq!(prs.merges.lock().unwrap().len(), 0, "merge-API не зовётся");
    assert_eq!(
        out.automerge_bounced, 1,
        "старая база — bounce как конфликт"
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#12=InProgress")),
        "строка уходит обновлять ветку: {log:?}"
    );
    assert!(
        log.iter().any(|l| {
            l.contains("comment#12=")
                && l.contains(
                    "базовая ветка ушла после рана — обнови ветку, верни в «Ревью результата»",
                )
        }),
        "коммент называет причину и лечение: {log:?}"
    );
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
            ci_verified: true,
            base_fresh: true,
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
            ci_verified: true,
            base_fresh: true,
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
            ci_verified: true,
            base_fresh: true,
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
            ci_verified: true,
            base_fresh: true,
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
    // строку не трогаем (#1232: ложный конфликт/green недопустим).
    // NFT-2 (#2212): Pending без горизонта — норма, десять тиков подряд
    // не дают ни комментария, ни счётчика состояния
    let mut t = task(9, Status::UserReview);
    carrier(&mut t, 9, true);
    let (u, board, _, _) = usecase(vec![t], PrState::Pending);
    for _ in 0..10 {
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(out.automerge_bounced, 0, "pending — не bounce");
        assert_eq!(out.automerge_accepted, 0, "pending — не мерж");
    }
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
async fn automerge_probe_error_bounces_to_work() {
    // #2422 (слово владельца): definitive-отказ пробы (Pr) — строку в
    // In Progress, а не вечный Review с одним комментом. Bounce несёт
    // причину. Реальный HTTP 500 с GitHub по границе варианта 1 владельца
    // (#2466) — transient, эпизодная публикация; здесь класс задан фейком.
    let (u, board) = probe_failing_usecase(90, "probe pulls/90: нет node_id PR", vec![]);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 1, "probe refused — bounce (#2422)");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#90=InProgress")),
        "строка возвращена в работу: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#90=")
            && l.contains("back to work — probe refused: pr: probe pulls/90: нет node_id PR")),
        "причина отказа в bounce-комментарии: {log:?}"
    );
}

#[tokio::test]
async fn automerge_bounce_write_failure_does_not_post_probe_comment() {
    // Ревью Low (#2212): отказ записи в bounce — не отказ пробы: текст
    // «проба PR отказала» там лгал бы (проба прошла, статус уже переводится)
    let mut t = task(93, Status::UserReview);
    carrier(&mut t, 93, true);
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Closed {
            head_ref: Some("work/task-93".into()),
        },
    );
    board
        .status_fails
        .store(true, std::sync::atomic::Ordering::Relaxed);

    let err = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert!(!matches!(err, UsecaseError::Pr(_)), "{err:?}");
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.contains("проба PR отказала")),
        "отказ bounce не комментируется текстом отказа пробы: {log:?}"
    );
}

/// Проба для пина среза 1 (#2466): строка 110 — PrTransient (инстанс
/// #2391), следующая строка обхода 111 — Closed (bounce виден в логе).
struct TransientThenClosedProbe;

#[async_trait]
impl PrGateway for TransientThenClosedProbe {
    async fn probe(
        &self,
        _repo: &str,
        pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        if pr.is_some_and(|u| u.contains("/pull/110")) {
            return Err(UsecaseError::PrTransient(
                "probe pulls/110: HTTP 401 Unauthorized".into(),
            ));
        }
        Ok(PrProbe {
            state: PrState::Closed {
                head_ref: Some("work/task-111".into()),
            },
            url: pr.map(str::to_string),
            head_sha: None,
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        unreachable!("сценарий пина среза 1 не мержит")
    }
}

#[tokio::test]
async fn automerge_probe_transient_no_bounce_one_comment_next_row_processed() {
    // #2466, инстанс #2391: инфраструктурный отказ пробы (401) — строка
    // остаётся в Review, ровно один комментарий на эпизод, run целиком
    // Ok, следующая строка обхода обработана (клин тика ловится здесь,
    // а не только отсутствием bounce).
    let mut t110 = task(110, Status::UserReview);
    carrier(&mut t110, 110, true);
    let mut t111 = task(111, Status::UserReview);
    carrier(&mut t111, 111, true);
    let board = Arc::new(FakeBoard {
        rows: vec![t110, t111].into(),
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
    let sessions: Arc<dyn crate::ports::AgentSessionGateway> = Arc::new(FakeSessions::new());
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        prs: Arc::new(TransientThenClosedProbe),
        clock: Arc::new(FixedClock),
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

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 0, "тик эпизода не падает (#2466)");
    assert_eq!(out.automerge_bounced, 1, "bounce только следующей строки");
    assert_eq!(comment_posts(&board, 110), 1, "один след на эпизод");
    {
        let log = board.log.lock().unwrap();
        assert!(
            !log.iter().any(|l| l.contains("status#110")),
            "строка остаётся в Review: {log:?}"
        );
        assert!(
            log.iter().any(|l| l.contains("status#111=InProgress")),
            "следующая строка обхода обработана (тика нет клина): {log:?}"
        );
        assert!(
            log.iter().any(|l| l.starts_with("comment#110=")
                && l.contains("проба PR отказала")
                && l.contains("HTTP 401")),
            "причина эпизода в задаче: {log:?}"
        );
    }

    // Второй тик с тем же ключом: молчит, run снова Ok.
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 0, "повторный тик эпизода не падает");
    assert_eq!(comment_posts(&board, 110), 1, "второго комментария нет");
}

#[tokio::test]
async fn automerge_probe_transient_leaves_one_comment_with_reason() {
    // NFT-1 (#2212) на контракте #2466: transient-отказ не молчит —
    // причина доходит до задачи; статус не меняется, run Ok.
    let (u, board) = probe_transient_usecase(90, "probe pulls/90: HTTP 401 Unauthorized", vec![]);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 0);
    assert_eq!(out.automerge_bounced, 0, "transient — не bounce");
    let expected = format!(
        "comment#90={}",
        TickUseCase::automerge_probe_failure_comment("probe pulls/90: HTTP 401 Unauthorized")
    );
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.as_str() == expected),
        "причина отказа в задаче: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("status#90")),
        "статус не меняется: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_transient_posts_when_comment_feed_read_fails() {
    // Fail-open (#2382): отказ чтения ленты не глушит причину
    let (u, board) =
        probe_transient_usecase(94, "probe pulls/94: HTTP 503 Service Unavailable", vec![]);
    board.comments_fails.store(true, Ordering::Relaxed);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 0);
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#94=") && l.contains("HTTP 503")),
        "причина опубликована при отказе чтения: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_transient_same_error_does_not_repeat_comment() {
    // Легаси-дедуп (#2212): лента уже несёт эпизодный след с той же
    // причиной — повторный тик молчит и усыновляет маркер
    let (u, board) = probe_transient_usecase(
        91,
        "probe pulls/91: HTTP 401 Unauthorized",
        vec![seeded_comment(91, "probe pulls/91: HTTP 401 Unauthorized")],
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.actions_failed, 0);
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#91=")),
        "второй тик с той же ошибкой не пишет: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_same_reset_different_countdown_does_not_repeat() {
    // #2382: тот же абсолютный reset, отсчёт ушёл — эпизод тот же
    let (u, board) = probe_transient_usecase(95, CORE_40, vec![seeded_comment(95, CORE_42)]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#95=")),
        "тот же reset при ином отсчёте не публикуется: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_same_secondary_different_retry_after_does_not_repeat() {
    // #2382: секунды Retry-After не входят в ключ эпизода
    let (u, board) =
        probe_transient_usecase(96, SECONDARY_240, vec![seeded_comment(96, SECONDARY_300)]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#96=")),
        "тот же secondary-эпизод при иных секундах не публикуется: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_new_reset_posts_another_comment() {
    // #2382: иное абсолютное время сброса — новый эпизод
    let (u, board) = probe_transient_usecase(97, CORE_NEW_RESET, vec![seeded_comment(97, CORE_42)]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("comment#97=")),
        "новый reset — новый комментарий: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_new_error_posts_another_comment() {
    // Дедуп по причине: причина сменилась — новый коммент доходит
    let (u, board) = probe_transient_usecase(
        92,
        "probe pulls/92: timeout",
        vec![seeded_comment(92, "probe pulls/92: HTTP 500")],
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#92=") && l.contains("timeout")),
        "новая причина — новый коммент: {log:?}"
    );
}

#[test]
fn automerge_probe_episode_key_pins() {
    // #2382: домен K — тело комментария с обеих сторон; относительные
    // длительности в ключ не входят, абсолютные факты и класс — входят
    let key = |error: &str| {
        TickUseCase::automerge_probe_episode_key(&TickUseCase::automerge_probe_failure_comment(
            error,
        ))
    };
    assert_eq!(key(CORE_42), key(CORE_40), "только отсчёт разный — равны");
    assert_eq!(
        key(SECONDARY_300),
        key(SECONDARY_240),
        "только секунды Retry-After разные — равны"
    );
    assert_ne!(
        key(CORE_42),
        key(CORE_NEW_RESET),
        "reset разный — ключи разные"
    );
    assert_ne!(
        key(SECONDARY_300),
        key(CORE_42),
        "Secondary против Core — ключи разные"
    );
    let plain = TickUseCase::automerge_probe_failure_comment("probe pulls/1: HTTP 401");
    assert_eq!(
        TickUseCase::automerge_probe_episode_key(&plain),
        plain,
        "текст без относительных длительностей ключ не меняет"
    );
}

#[tokio::test]
async fn automerge_probe_episode_two_failing_ticks_one_comment() {
    // #2382 (а): пустая лента оба тика — маркер держит эпизод без ленты;
    // контракт #2466: оба run Ok, actions_failed не растёт
    let (u, board, _probe) = switchable_probe_usecase(98, vec![]);
    let out1 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let out2 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out1.actions_failed, 0);
    assert_eq!(out2.actions_failed, 0);
    assert_eq!(comment_posts(&board, 98), 1, "один след на эпизод");
}

#[tokio::test]
async fn automerge_probe_episode_success_between_failures_reposts() {
    // #2382 (б): успешная проба закрывает эпизод — тот же отказ после
    // успеха публикуется снова
    let (u, board, probe) = switchable_probe_usecase(101, vec![]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_42.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(comment_posts(&board, 101), 2, "новый эпизод после успеха");
}

#[tokio::test]
async fn automerge_probe_episode_new_reason_at_live_marker_reposts_and_takes() {
    // #2382 (в): смена причины при живом маркере — публикация, маркер
    // становится новым ключом (третий тик молчит)
    let (u, board, probe) = switchable_probe_usecase(102, vec![]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail("probe pulls/102: timeout".to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(comment_posts(&board, 102), 2, "K1 и K2 — по одному следу");
}

#[tokio::test]
async fn automerge_probe_episode_legacy_intervening_comment_adopts_marker() {
    // #2382 (г): последний коммент ленты посторонний — легаси-ветка всё
    // равно находит эпизодный след глубже и усыновляет маркер: второй тик
    // молчит даже при упавшей ленте (иначе fail-open опубликовал бы дубль)
    let unrelated = CommentRef {
        id: "c-other".to_string(),
        created_ms: 3,
        database_id: None,
        body: "посторонний комментарий".to_string(),
        actor_kind: "user".to_string(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::User,
    };
    let (u, board, probe) =
        switchable_probe_usecase(103, vec![seeded_comment(103, CORE_42), unrelated]);
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(comment_posts(&board, 103), 0, "дубля легаси-эпизода нет");
    board.comments_fails.store(true, Ordering::Relaxed);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        comment_posts(&board, 103),
        0,
        "маркер усыновлён: молчание без чтения ленты"
    );
}

#[tokio::test]
async fn automerge_probe_episode_post_failure_retries_next_tick() {
    // #2382 (приёмка) на контракте #2466: пост упал — маркер не поставлен,
    // run Ok с одним ростом actions_failed, следующий тик публикует след
    let (u, board, _probe) = switchable_probe_usecase(104, vec![]);
    board.comment_fails.store(true, Ordering::Relaxed);
    let out1 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out1.actions_failed, 1,
        "неудачный пост — один рост счётчика"
    );
    assert_eq!(comment_posts(&board, 104), 0, "пост не состоялся");
    board.comment_fails.store(false, Ordering::Relaxed);
    let out2 = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.actions_failed, 0);
    assert_eq!(
        comment_posts(&board, 104),
        1,
        "след опубликован со второй попытки"
    );
}

#[tokio::test]
async fn automerge_probe_episode_observe_tick_does_not_close_episode() {
    // #2382: observe-тик пробу не выполняет и эпизод не закрывает —
    // тот же отказ после observe молчит по маркеру
    let (u, board, probe) = switchable_probe_usecase(105, vec![]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Observe, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        comment_posts(&board, 105),
        1,
        "observe не закрывает эпизод: повтор того же reset молчит"
    );
}

#[tokio::test]
async fn automerge_probe_episode_merged_between_failures_reposts() {
    // #2382: закрывает эпизод любой Ok пробы, не только Pending —
    // Merged между двумя одинаковыми отказами даёт второй след
    let (u, board, probe) = switchable_probe_usecase(106, vec![]);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Merged;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        comment_posts(&board, 106),
        2,
        "эпизод закрыт Merged — новый отказ публикуется снова"
    );
}

#[tokio::test]
async fn automerge_probe_episode_secondary_success_between_failures_reposts() {
    // #2382: закрытый успехом secondary-эпизод публикуется снова при том
    // же ключе (секунды Retry-After в ключ не входят)
    let (u, board, probe) = switchable_probe_usecase(107, vec![]);
    *probe.mode.lock().unwrap() = ProbeMode::Fail(SECONDARY_300.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(SECONDARY_240.to_string());
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(comment_posts(&board, 107), 2, "новый след после успеха");
}

//! Автомерж строк: PR-ячейки, зелёный CI, конфликты, отказ пробы.

use super::*;
use crate::error::UsecaseError;
use crate::ports::{PrGateway, PrProbe, PrState};
use async_trait::async_trait;

/// Проба, которая всегда отказывает (#2212; инстанс origa#2052 — `pr["id"]`
/// вместо `node_id` давал Err на каждом открытом PR при зелёных тестах).
struct FailingProbe {
    error: String,
}

#[async_trait]
impl PrGateway for FailingProbe {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        Err(UsecaseError::Pr(self.error.clone()))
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
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        quota: None,
    };
    (u, board)
}

/// Переключаемый пробник (#2382): ошибка или Pending — для мульти-тик
/// сценариев эпизода (успех между отказами, смена причины).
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
            ProbeMode::Fail(error) => Err(UsecaseError::Pr(error.clone())),
            ProbeMode::Pending => Ok(PrProbe {
                state: PrState::Pending,
                url: None,
            }),
            ProbeMode::Merged => Ok(PrProbe {
                state: PrState::Merged,
                url: None,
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
        quota: None,
    };
    (u, board, probe)
}

fn comment_posts(board: &FakeBoard, number: u64) -> usize {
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

#[tokio::test]
async fn automerge_red_ci_bounces_to_in_progress() {
    let mut t = task(4, Status::UserReview);
    carrier(&mut t, 4, true);
    let (u, board, _, _) = usecase(
        vec![t],
        PrState::Open {
            mergeable: true,
            ci_green: false,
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
async fn automerge_probe_error_leaves_one_comment_with_reason() {
    // NFT-1 (#2212): отказ пробы не молчит — причина доходит до задачи;
    // статус и счётчик bounce не меняются (это не возврат в работу)
    let (u, board) = probe_failing_usecase(90, "GET /pull/90 → HTTP 500", vec![]);
    let err = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    assert!(matches!(err, UsecaseError::Pr(_)), "{err:?}");
    // Ревью Low: пин полного текста — возврат к error.to_string()
    // (двойной префикс «pr:») этот тест больше не пропустит
    let expected = format!(
        "comment#90={}",
        TickUseCase::automerge_probe_failure_comment("GET /pull/90 → HTTP 500")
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
async fn automerge_probe_error_posts_when_comment_feed_read_fails() {
    // Ревью Low: fail-open — отказ чтения ленты не глушит причину:
    // warn в лог, коммент публикуется
    let (u, board) = probe_failing_usecase(94, "GET /pull/94 → HTTP 500", vec![]);
    board.comments_fails.store(true, Ordering::Relaxed);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    let log = board.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|l| l.starts_with("comment#94=") && l.contains("HTTP 500")),
        "причина опубликована при отказе чтения: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_same_error_does_not_repeat_comment() {
    // NFT-1 (#2212): лента уже несёт коммент нашего класса с той же
    // причиной — повторный тик молчит (дедуп по последнему комментарию)
    let (u, board) = probe_failing_usecase(
        91,
        "GET /pull/91 → HTTP 500",
        vec![seeded_comment(91, "GET /pull/91 → HTTP 500")],
    );

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#91=")),
        "второй тик с той же ошибкой не пишет: {log:?}"
    );
}

#[tokio::test]
async fn automerge_bounce_write_failure_does_not_post_probe_comment() {
    // Ревью Low (#2212): отказ записи в bounce — не отказ пробы: текст
    // «проба PR отказала» там лгал бы (проба прошла, статус уже переводится)
    let mut t = task(93, Status::UserReview);
    carrier(&mut t, 93, true);
    let (u, board, _, _) = usecase(vec![t], PrState::Closed);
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

const CORE_42: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 15:05 UTC (in ~42 min) — wait or defer the turn";
const CORE_40: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 15:05 UTC (in ~40 min) — wait or defer the turn";
const CORE_NEW_RESET: &str = "GitHub rate limit (core): the quota is exhausted, reset 2026-12-13 16:05 UTC (in ~40 min) — wait or defer the turn";
const SECONDARY_300: &str =
    "GitHub rate limit (secondary): Retry-After 300s — back off, do not hammer retries";
const SECONDARY_240: &str =
    "GitHub rate limit (secondary): Retry-After 240s — back off, do not hammer retries";

#[tokio::test]
async fn automerge_probe_error_same_reset_different_countdown_does_not_repeat() {
    // #2382: тот же абсолютный reset, отсчёт ушёл — эпизод тот же,
    // второго комментария нет
    let (u, board) = probe_failing_usecase(95, CORE_40, vec![seeded_comment(95, CORE_42)]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#95=")),
        "тот же reset при ином отсчёте не публикуется: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_same_secondary_different_retry_after_does_not_repeat() {
    // #2382, слово владельца «Оба фрагмента»: секунды Retry-After не
    // входят в ключ эпизода
    let (u, board) =
        probe_failing_usecase(96, SECONDARY_240, vec![seeded_comment(96, SECONDARY_300)]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("comment#96=")),
        "тот же secondary-эпизод при иных секундах не публикуется: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_new_reset_posts_another_comment() {
    // #2382: иное абсолютное время сброса — новый эпизод
    let (u, board) = probe_failing_usecase(97, CORE_NEW_RESET, vec![seeded_comment(97, CORE_42)]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("comment#97=")),
        "новый reset — новый комментарий: {log:?}"
    );
}

#[tokio::test]
async fn automerge_probe_error_new_error_posts_another_comment() {
    // Дедуп по причине: в ленте коммент с прежней ошибкой, причина сменилась
    // — новый коммент доходит, старый текст его не глушит
    let (u, board) = probe_failing_usecase(
        92,
        "GET /pull/92 → timeout",
        vec![seeded_comment(92, "GET /pull/92 → HTTP 500")],
    );

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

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
    let plain = TickUseCase::automerge_probe_failure_comment("GET /pull/1 → HTTP 500");
    assert_eq!(
        TickUseCase::automerge_probe_episode_key(&plain),
        plain,
        "текст без относительных длительностей ключ не меняет"
    );
}

#[tokio::test]
async fn automerge_probe_episode_two_failing_ticks_one_comment() {
    // #2382 (а): пустая лента оба тика — маркер держит эпизод без ленты
    let (u, board, _probe) = switchable_probe_usecase(98, vec![]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(comment_posts(&board, 98), 1, "один след на эпизод");
}

#[tokio::test]
async fn automerge_probe_episode_success_between_failures_reposts() {
    // #2382 (б): успешная проба закрывает эпизод — тот же отказ после
    // успеха публикуется снова
    let (u, board, probe) = switchable_probe_usecase(101, vec![]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_42.to_string());
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(comment_posts(&board, 101), 2, "новый эпизод после успеха");
}

#[tokio::test]
async fn automerge_probe_episode_new_reason_at_live_marker_reposts_and_takes() {
    // #2382 (в): смена причины при живом маркере — публикация, маркер
    // становится новым ключом (третий тик молчит)
    let (u, board, probe) = switchable_probe_usecase(102, vec![]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    *probe.mode.lock().unwrap() = ProbeMode::Fail("GET /pull/102 → timeout".to_string());
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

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
    };
    let (u, board, probe) =
        switchable_probe_usecase(103, vec![seeded_comment(103, CORE_42), unrelated]);
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    assert_eq!(comment_posts(&board, 103), 0, "дубля легаси-эпизода нет");

    board.comments_fails.store(true, Ordering::Relaxed);
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    assert_eq!(
        comment_posts(&board, 103),
        0,
        "маркер усыновлён: молчание без чтения ленты"
    );
}

#[tokio::test]
async fn automerge_probe_episode_post_failure_retries_next_tick() {
    // #2382 (приёмка): пост упал — маркер не поставлен, следующий тик
    // публикует след
    let (u, board, _probe) = switchable_probe_usecase(104, vec![]);
    board.comment_fails.store(true, Ordering::Relaxed);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    board.comment_fails.store(false, Ordering::Relaxed);
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(
        comment_posts(&board, 104),
        1,
        "след опубликован со второй попытки"
    );
}

#[test]
fn automerge_probe_episode_key_multiple_relative_fragments() {
    // #2382, пин тестера: нормализация работает по всем вхождениям, а не
    // только по первому; абсолютные факты в любом фрагменте ключ разводят
    let key = |body: &str| TickUseCase::automerge_probe_episode_key(body);
    let a = "reset 2026-12-13 15:05 UTC (in ~42 min), зеркало (in ~42 min); Retry-After 300s и Retry-After 300s";
    let b = "reset 2026-12-13 15:05 UTC (in ~40 min), зеркало (in ~39 min); Retry-After 240s и Retry-After 7s";
    assert_eq!(key(a), key(b), "все относительные фрагменты вырезаны");
    let c = "reset 2026-12-13 15:05 UTC (in ~40 min), зеркало 2026-12-13 16:05 UTC (in ~39 min); Retry-After 240s и Retry-After 7s";
    assert_ne!(
        key(a),
        key(c),
        "абсолютное время второго сброса входит в ключ"
    );
}

#[tokio::test]
async fn automerge_probe_episode_observe_tick_does_not_close_episode() {
    // #2382, пин тестера: observe-тик пробу не выполняет и эпизод не
    // закрывает — тот же отказ после observe молчит по маркеру
    let (u, board, probe) = switchable_probe_usecase(105, vec![]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Observe, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(
        comment_posts(&board, 105),
        1,
        "observe не закрывает эпизод: повтор того же reset молчит"
    );
}

#[tokio::test]
async fn automerge_probe_episode_merged_between_failures_reposts() {
    // #2382, пин тестера: закрывает эпизод любой Ok пробы, не только
    // Pending — Merged между двумя одинаковыми отказами даёт второй след
    let (u, board, probe) = switchable_probe_usecase(106, vec![]);

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    *probe.mode.lock().unwrap() = ProbeMode::Merged;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(CORE_40.to_string());
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(
        comment_posts(&board, 106),
        2,
        "эпизод закрыт Merged — новый отказ публикуется снова"
    );
}

#[tokio::test]
async fn automerge_probe_episode_secondary_success_between_failures_reposts() {
    // #2382, пин тестера: закрытый успехом secondary-эпизод публикуется
    // снова при том же ключе (секунды Retry-After в ключ не входят)
    let (u, board, probe) = switchable_probe_usecase(107, vec![]);
    *probe.mode.lock().unwrap() = ProbeMode::Fail(SECONDARY_300.to_string());

    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();
    *probe.mode.lock().unwrap() = ProbeMode::Pending;
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    *probe.mode.lock().unwrap() = ProbeMode::Fail(SECONDARY_240.to_string());
    let _ = u.run(&plan(Mode::Live, 7)).await.unwrap_err();

    assert_eq!(comment_posts(&board, 107), 2, "новый след после успеха");
}

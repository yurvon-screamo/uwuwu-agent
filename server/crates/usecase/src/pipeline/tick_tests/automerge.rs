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

/// Гонка мержа (#2440, инстанс #2425): первая проба — зелёный Open,
/// merge-API отвечает 405 «already in progress», перепроба видит
/// `second` — bounce нет, строка остаётся в Review.
struct RaceProbe {
    calls: std::sync::atomic::AtomicUsize,
    second: PrState,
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
        let state = if n == 0 {
            PrState::Open {
                mergeable: true,
                ci_green: true,
                base_fresh: true,
            }
        } else {
            self.second
        };
        Ok(PrProbe {
            state,
            url: Some("https://github.com/a/c/pull/84".into()),
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        Err(UsecaseError::Pr(
            "merge #84: HTTP 405 Method Not Allowed: Merge already in progress".into(),
        ))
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
        prs: Arc::new(RaceProbe {
            calls: std::sync::atomic::AtomicUsize::new(0),
            second: PrState::Merged,
        }),
        clock: Arc::new(FixedClock),
        state: Arc::new(MemState(Mutex::default())),
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        quota: None,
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

/// Тик Review-строки с произвольной пробой (пины #2439: Deferred и
/// перепроба гонки через кэш).
fn usecase_with_prs(number: u64, prs: Arc<dyn PrGateway>) -> (TickUseCase, Arc<FakeBoard>) {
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
        quota: None,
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
        Arc::new(RaceProbe {
            calls: std::sync::atomic::AtomicUsize::new(0),
            second: PrState::Deferred {
                reset_epoch: None,
                retry_after_secs: Some(300),
            },
        }),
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
    let inner = Arc::new(RaceProbe {
        calls: std::sync::atomic::AtomicUsize::new(0),
        second: PrState::Merged,
    });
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
async fn automerge_probe_error_bounces_to_work() {
    // #2422 (слово владельца): проба отказала — строку в In Progress,
    // а не вечный Review с одним комментом. Bounce несёт причину.
    let (u, board) = probe_failing_usecase(90, "GET /pull/90 → HTTP 500", vec![]);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 1, "probe refused — bounce (#2422)");
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.contains("status#90=InProgress")),
        "строка возвращена в работу: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("comment#90=")
            && l.contains("back to work — probe refused: pr: GET /pull/90 → HTTP 500")),
        "причина отказа в bounce-комментарии: {log:?}"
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

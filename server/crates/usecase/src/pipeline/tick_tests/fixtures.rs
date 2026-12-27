//! Фикстуры/билдеры юнит-тестов тика.

use super::kit::*;
use crate::pipeline::tick::{BoardPlan, Mode, TickPlan, TickUseCase};
use crate::ports::{AgentSessionGateway, Clock, CommentRef, PrState};
use crate::router::SessionRouter;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use uwuwu_domain::{PeakWindow, Slot, SpawnPolicy, Status, Task, TaskFields};

pub(super) fn board_plan() -> BoardPlan {
    BoardPlan {
        project: "p".into(),
        board: "B".into(),
        repo: "a/c".into(),
        checkout: "/tmp/checkout".into(),
        env_root: "/tmp/env".into(),
        master_ci_applies: false,
        fast_pair: false,
    }
}

pub(super) fn plan(mode: Mode, cup: usize) -> TickPlan {
    TickPlan {
        mode,
        policy: SpawnPolicy {
            cup,
            peak: PeakWindow {
                enabled: false,
                start_min: 0,
                end_min: 0,
            },
        },
        boards: vec![board_plan()],
    }
}

pub(super) fn usecase(
    rows: Vec<Task>,
    pr: PrState,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    usecase_with_state(rows, pr, Arc::new(MemState(Mutex::default())))
}

/// Базовый тестовый юзкейс (эталон): пустая доска, `FakeSessions`-юниформ,
/// `FakePrs` с `PrState::Missing`, `FixedClock`, свежий `MemState`,
/// `models_fixture()`, `boot_ms: 0`, `quota`/`master_ci`/`writer: None` и
/// дефолтные рантайм-состояния. Остальные литералы в `tick_tests` —
/// структурный апдейт поверх базы (`TickUseCase { .., ..base_usecase() }`),
/// новое поле юзкейса правится только в примитиве `usecase_with_state`.
pub(super) fn base_usecase() -> TickUseCase {
    usecase_with_state(
        vec![],
        PrState::Missing,
        Arc::new(MemState(Mutex::default())),
    )
    .0
}

/// Единственный полный литерал `TickUseCase` в `tick_tests`: остальные —
/// FRU поверх `base_usecase()`. Новое поле юзкейса добавляется сюда.
pub(super) fn usecase_with_state(
    rows: Vec<Task>,
    pr: PrState,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions::new());
    let prs = Arc::new(FakePrs {
        state: pr,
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
        clock: Arc::new(FixedClock),
        state,
        models: Arc::new(crate::spawn_models::models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        fast_pair_policy: None,
        writer: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
        turn_returns: Default::default(),
    };
    (u, board, sessions, prs)
}

/// План с включённым пик-окном 06:00–10:00 UTC (PeakClock — внутри него).
pub(super) fn peak_plan(mode: Mode, cup: usize) -> TickPlan {
    TickPlan {
        mode,
        policy: SpawnPolicy {
            cup,
            peak: PeakWindow {
                enabled: true,
                start_min: 360,
                end_min: 600,
            },
        },
        boards: vec![board_plan()],
    }
}

/// Общий билдер тик-фикстуры: fake-компоненты + юзкейс (дедуп семейства
/// билдеров — ревью #1310 Low; в поле TickUseCase меняется одно место).
pub(super) fn fixture_usecase_with_models(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    state: Arc<MemState>,
    clock: Arc<dyn Clock>,
    sessions: FakeSessions,
    models: Arc<crate::spawn_models::SpawnModels>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments,
        fields_fails: AtomicBool::new(false),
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
        models,
        ..base_usecase()
    };
    (u, board, sessions, prs)
}

pub(super) fn fixture_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    state: Arc<MemState>,
    clock: Arc<dyn Clock>,
    sessions: FakeSessions,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    fixture_usecase_with_models(
        rows,
        comments,
        state,
        clock,
        sessions,
        Arc::new(crate::spawn_models::models_fixture()),
    )
}

/// Карта, где все этапы на GLM — пик-гейт (#1680) должен держать их как раньше.
pub(super) fn glm_models() -> Arc<crate::spawn_models::SpawnModels> {
    let glm = uwuwu_domain::SpawnModel::parse(&peak_raw()).expect("glm-модель");
    let aliases = crate::model_aliases::ModelAliases::new(glm.clone(), glm.clone(), glm);
    Arc::new(crate::spawn_models::SpawnModels::new(
        aliases,
        crate::spawn_models::test_assignments(),
        PEAK_PROVIDER.to_string(),
    ))
}

/// Явная карта через `from_config` — тесты сдвига не зависят от канон-
/// конструктора, который удаляет #1726.
pub(super) fn explicit_models() -> Arc<crate::spawn_models::SpawnModels> {
    let raws: HashMap<String, String> = [
        ("flash", &flash_raw()),
        ("common", &common_raw()),
        ("smart", &smart_raw()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| (key, alias.as_str().to_string()))
        .collect();
    Arc::new(
        crate::spawn_models::SpawnModels::from_config(&raws, &assignments, PEAK_PROVIDER)
            .expect("явная карта валидна"),
    )
}

/// Явная пик-карта: smart живёт у провайдера пика, flash/common —
/// синтетика фикстура. Пик-сценарии правят именно поведение окна,
/// поэтому карту собирают сами, а не берут живую.
pub(super) fn explicit_peak_models() -> Arc<crate::spawn_models::SpawnModels> {
    let raws: HashMap<String, String> = [
        ("flash", &flash_raw()),
        ("common", &common_raw()),
        ("smart", &peak_raw()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    let assignments = crate::spawn_models::test_assignments()
        .into_iter()
        .map(|(key, alias)| (key, alias.as_str().to_string()))
        .collect();
    Arc::new(
        crate::spawn_models::SpawnModels::from_config(&raws, &assignments, PEAK_PROVIDER)
            .expect("явная пик-карта валидна"),
    )
}

/// Юзкейс в пик-окне с настраиваемыми комментами (будильник-сценарии).
pub(super) fn peak_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    fixture_usecase_with_models(
        rows,
        comments,
        state,
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    )
}

/// Юзкейс с готовым моком сессий (сценарии list_fails и пр.).
pub(super) fn usecase_with_sessions(
    rows: Vec<Task>,
    pr: PrState,
    sessions: FakeSessions,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, Arc<FakePrs>) {
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: Vec::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: pr,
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
        state,
        ..base_usecase()
    };
    (u, board, sessions, prs)
}

pub(super) fn task(n: u64, status: Status) -> Task {
    Task::new(n, format!("t{n}"), status)
}

/// Роутинг тика «проект → executor» (#1248): юзкейс на двух фейк-гейтвеях
/// (дефолт node-a + named node-b), проект → named — как memory-multi конфиг.
/// Возвращает юзкейс и оба гейтвея (default, named).
pub(super) fn routed_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    clock: Arc<dyn Clock>,
    default_gw: Arc<FakeSessions>,
    named_gw: Arc<FakeSessions>,
) -> TickUseCase {
    TickUseCase {
        board: Arc::new(FakeBoard {
            rows: rows.into(),
            log: Mutex::default(),
            comments,
            fields_fails: AtomicBool::new(false),
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
        }),
        sessions: Arc::new(SessionRouter::new(
            "node-a",
            default_gw.clone(),
            Vec::new(),
            std::collections::HashMap::from([(
                "game-project".to_string(),
                named_gw.clone() as Arc<dyn AgentSessionGateway>,
            )]),
        )),
        clock,
        ..base_usecase()
    }
}

/// План тика с routed-доской (проект game-project).
pub(super) fn routed_plan(mode: Mode) -> TickPlan {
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
        boards: vec![BoardPlan {
            project: "game-project".into(),
            board: "B".into(),
            repo: "a/c".into(),
            checkout: "/tmp/checkout".into(),
            env_root: "/tmp/env".into(),
            master_ci_applies: false,
            fast_pair: false,
        }],
    }
}

/// Задача In Progress с живой дев-сессией (wake-сценарии #1204).
pub(super) fn dev_task(n: u64, session: &str) -> Task {
    let mut t = task(n, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    t.apply_fields(f);
    t
}

/// Задача Plan review с живой сессией план-ревьюера (окно вердикта #1533).
pub(super) fn plan_review_task(n: u64, session: &str) -> Task {
    let mut t = task(n, Status::ReviewPlan);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse(session).unwrap(),
    );
    t.apply_fields(f);
    t
}

/// Комментарий хвоста будильника (#2682-тестер): id, штамп автора,
/// канал, время создания и тело. Общий билдер для echo_role_*-пинов.
pub(super) fn comment_ref(
    id: &str,
    actor_kind: &str,
    channel: crate::ports::CommentChannel,
    created_ms: u64,
    body: &str,
) -> CommentRef {
    CommentRef {
        actor_kind: actor_kind.into(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms,
        body: body.into(),
    }
}

/// uwuwu#1798: именованный фикстур моделей — явные значения, не второй
/// источник из встроенного конфига.
pub(super) const PEAK_PROVIDER: &str = "zai-coding-plan";
const FLASH_RAW: &str = "test/flash-model#high";
const SMART_RAW: &str = "test/smart-model#max";
const COMMON_RAW: &str = "test/common-model#high";

pub(super) fn flash_raw() -> String {
    FLASH_RAW.to_string()
}
pub(super) fn smart_raw() -> String {
    SMART_RAW.to_string()
}
pub(super) fn common_raw() -> String {
    COMMON_RAW.to_string()
}

/// Модель целевого провайдера пика — из `[pipeline] peak_provider`,
/// а не из алиаса `smart`: смена smart не должна ломать тесты пика.
pub(super) fn peak_raw() -> String {
    format!("{PEAK_PROVIDER}/glm-test#high")
}

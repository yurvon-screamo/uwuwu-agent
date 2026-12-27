//! E2E носитель→тик на MemoryHub (#1616): direct-флаг доезжает через
//! enrichment (carrier-запись state.fields мока), decide не спавнит
//! direct-строку; контрольная untracked-строка спавнится как раньше —
//! канон fast-track не задет. Пин синхронизации мока: без записи
//! state.fields в set_board_cells проекция read_board молча сбрасывает
//! флаг, и тик спавнит дубль (механизм инстанса saas-project #1611).

use std::sync::Arc;

use uwuwu_domain::{PeakWindow, Slot, SpawnPolicy, Status, UtcMinute};
use uwuwu_usecase::{
    BoardPlan, Clock, Mode, PrGateway, PrProbe, PrState, SessionRouter, TaskBoardRepo, TickPlan,
    TickUseCase, UsecaseResult,
};

use crate::api::test_support::{models_fixture, StubSessions, StubState};
use crate::mockhub::MemoryHub;

struct FixedClock;

impl Clock for FixedClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 0,
            weekday: 1,
        }
    }

    fn now_ms(&self) -> u64 {
        0
    }
}

struct StubPrs;

#[async_trait::async_trait]
impl PrGateway for StubPrs {
    async fn probe(
        &self,
        _project_repo: &str,
        _pr_url: Option<&str>,
        _branch: Option<&str>,
    ) -> UsecaseResult<PrProbe> {
        Ok(PrProbe {
            state: PrState::Missing,
            url: None,
            head_sha: None,
        })
    }

    async fn merge(&self, _project_repo: &str, _pr_url: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

fn plan() -> TickPlan {
    TickPlan {
        mode: Mode::Live,
        policy: SpawnPolicy {
            cup: 7,
            peak: PeakWindow::default(),
        },
        boards: vec![BoardPlan {
            project: "sandbox".into(),
            board: "Задачи sandbox".into(),
            repo: "o/r".into(),
            checkout: "/tmp/checkout".into(),
            env_root: "/tmp/env".into(),
            master_ci_applies: false,
            fast_pair: false,
        }],
    }
}

fn usecase(board: Arc<MemoryHub>) -> TickUseCase {
    TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(Arc::new(StubSessions))),
        prs: Arc::new(StubPrs),
        clock: Arc::new(FixedClock),
        state: Arc::new(StubState::default()),
        models: Arc::new(models_fixture()),
        boot_ms: 0,
        peak_continued_sessions: Default::default(),
        quota: None,
        master_ci: None,
        writer: None,
        fast_pair_policy: None,
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
        turn_returns: Default::default(),
    }
}

#[tokio::test]
async fn tick_never_spawns_direct_row_but_spawns_untracked_control() {
    let memory = Arc::new(MemoryHub::with_seed(Some((1, Status::InProgress))));
    // флаг direct через set_board_cells — как прод-носитель (REST-поле);
    // мутация материализует сид (ensure_seed ленив), next_number = 2
    memory
        .set_board_cells("Задачи sandbox", 1, None, None, Some(true), None, None)
        .await
        .expect("direct cell");
    let control = memory
        .create_issue(
            "Задачи sandbox",
            "sandbox",
            "контрольная untracked In Progress",
            "",
            None,
        )
        .await
        .expect("control row");
    assert_eq!(control, 2, "контрольная строка — №2, сид не задет");
    memory
        .set_status("Задачи sandbox", control, Status::InProgress)
        .await
        .expect("control In Progress");

    let out = usecase(memory.clone()).run(&plan()).await.expect("tick");

    // direct-строка: проекция носит флаг, дев-ячейка пуста — спавна нет
    let board = memory.read_board("Задачи sandbox").await.expect("board");
    let row1 = board.iter().find(|t| t.number() == 1).expect("row 1");
    assert!(row1.direct(), "проекция read_board несёт direct=true");
    let fields1 = memory.issue_fields(1).await.expect("fields 1");
    assert!(fields1.direct(), "enrichment видит флаг (state.fields)");
    assert!(
        fields1.session(Slot::Dev).is_none(),
        "дев-ячейка direct-строки пуста — спавна не было"
    );

    // контрольная untracked In Progress — канон fast-track жив
    assert_eq!(
        out.spawns_done, 1,
        "ровно один спавн — контрольная строка; direct не спавнится"
    );
    let fields2 = memory.issue_fields(control).await.expect("fields 2");
    assert!(
        fields2.session(Slot::Dev).is_some(),
        "контрольная строка получила исполнителя"
    );
}

/// Пин сноса волны фабричного аналитика (uwuwu#3250, срез 3): в сборке
/// сайдкаров нет `analys` — строки в Analys фабрика больше не разбирает.
#[test]
fn sidecars_have_no_analys_3250() {
    use crate::api::test_support::StubWiki;
    use crate::state::StateStore;
    let cfg = crate::config::tests::load_text(&crate::config::tests::committed_config())
        .expect("носитель грузится");
    let plan = Arc::new(cfg.to_tick_plan().expect("план тика строится"));
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let hub = Arc::new(MemoryHub::from_env());
    let state_path =
        std::env::temp_dir().join(format!("uwu-3250-sidecars-{}.json", std::process::id()));
    let state = Arc::new(StateStore::load(state_path.clone(), clock.clone()));
    let board: Arc<dyn TaskBoardRepo> = hub.clone();
    let sidecars = crate::build_sidecars(crate::SidecarDeps {
        boards_info: plan
            .boards
            .iter()
            .map(|b| (b.project.clone(), b.board.clone(), b.checkout.clone()))
            .collect(),
        wiki: Arc::new(StubWiki),
        sessions: Arc::new(SessionRouter::uniform(Arc::new(StubSessions))),
        clock: clock.clone(),
        spawn_models: Arc::new(models_fixture()),
        plan: plan.clone(),
        state: state.clone(),
        board: board.clone(),
        usecase: Arc::new(usecase(hub)),
        semantic_backend: None,
        env_gc_hours: 0,
        env_gc_observe: true,
        pipeline: cfg.pipeline.clone(),
    });
    let _ = std::fs::remove_file(&state_path);
    let names: Vec<&str> = sidecars.iter().map(|s| s.name.as_str()).collect();
    assert!(
        !names.contains(&"analys"),
        "сайдкара analys нет после сноса волны (#3250): {names:?}"
    );
}

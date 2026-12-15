//! Пины пробы доставки (#2610, S1): адаптер на фейковом шлюзе
//! исполнителя — достижимость Delivered именно через прод-канал
//! (bootstrap-сессия + run_shell), Unknown-ветки и self-reap.

use super::*;
use crate::error::UsecaseError;
use crate::ports::{AssistantReply, Liveness};
use async_trait::async_trait;
use std::sync::Mutex;
use uwuwu_domain::UtcMinute;

struct FixedClock(u64);
impl Clock for FixedClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        self.0
    }
}

#[derive(Clone)]
enum ShellOutcome {
    Output(String),
    None,
    Err(String),
}

struct FakeGateway {
    create_fails: bool,
    shell: ShellOutcome,
    list: Vec<SessionInfo>,
    created: Mutex<Vec<SessionSpec>>,
    deleted: Mutex<Vec<String>>,
    commands: Mutex<Vec<String>>,
}

impl FakeGateway {
    fn new(shell: ShellOutcome) -> Self {
        Self {
            create_fails: false,
            shell,
            list: Vec::new(),
            created: Mutex::new(Vec::new()),
            deleted: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
        }
    }
    fn session(id: &str, title: &str, updated_ms: u64, busy: bool) -> SessionInfo {
        SessionInfo {
            id: id.to_string(),
            title: title.to_string(),
            agent: String::new(),
            directory: String::new(),
            updated_ms,
            parent_id: None,
            outcome: String::new(),
            total_tokens: 0,
            busy,
        }
    }
}

#[async_trait]
impl AgentSessionGateway for FakeGateway {
    async fn create_session(&self, spec: &SessionSpec) -> crate::error::UsecaseResult<String> {
        if self.create_fails {
            return Err(UsecaseError::Session("executor down".into()));
        }
        self.created.lock().expect("lock").push(spec.clone());
        Ok("probe-session".to_string())
    }
    async fn prompt(&self, _s: &str, _t: &str) -> crate::error::UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(
        &self,
        _s: &str,
        _n: &str,
        _a: &str,
        _b: u64,
    ) -> crate::error::UsecaseResult<()> {
        Ok(())
    }
    async fn run_shell(
        &self,
        _s: &str,
        command: &str,
        _b: u64,
    ) -> crate::error::UsecaseResult<Option<String>> {
        self.commands
            .lock()
            .expect("lock")
            .push(command.to_string());
        match &self.shell {
            ShellOutcome::Output(t) => Ok(Some(t.clone())),
            ShellOutcome::None => Ok(None),
            ShellOutcome::Err(e) => Err(UsecaseError::Session(e.clone())),
        }
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn delete_session(&self, session: &str) -> crate::error::UsecaseResult<()> {
        self.deleted.lock().expect("lock").push(session.to_string());
        Ok(())
    }
    async fn last_activity_ms(&self, _s: &str) -> crate::error::UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(
        &self,
        _s: &str,
    ) -> crate::error::UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> crate::error::UsecaseResult<Vec<SessionInfo>> {
        Ok(self.list.clone())
    }
    async fn export_session(&self, _s: &str) -> crate::error::UsecaseResult<String> {
        Ok(String::new())
    }
}

const NOW: u64 = 1_000_000;
const DEADLINE: u64 = 10_000;

fn make_probe(fake: Arc<FakeGateway>) -> GatewayBranchProbe {
    let mut boards = HashMap::new();
    boards.insert(
        "Задачи uwuwu".to_string(),
        BoardProbeCtx {
            project: "uwuwu".to_string(),
            checkout: "/srv/checkout".to_string(),
        },
    );
    let gateway_for: Arc<dyn Fn(&str) -> Gateway + Send + Sync> =
        Arc::new(move |_project: &str| -> Gateway { fake.clone() as Gateway });
    GatewayBranchProbe::new(
        boards,
        gateway_for,
        SpawnModel::parse("test/model#high").expect("model"),
        Arc::new(FixedClock(NOW)),
        DEADLINE,
    )
}

#[tokio::test]
async fn delivered_through_production_channel() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Output(
        "BRANCH-PROBE main=master form=remote ahead=0\n".into(),
    )));
    let probe = make_probe(fake.clone());
    let out = probe.probe("Задачи uwuwu", "work/task-1").await;
    assert_eq!(out, BranchDelivery::Delivered, "ahead=0 — доставлено");
    let created = fake.created.lock().expect("lock");
    assert_eq!(created.len(), 1, "bootstrap-сессия создана");
    assert_eq!(created[0].directory, "/srv/checkout", "cwd — чекаут доски");
    assert_eq!(created[0].title, "branch-probe Задачи uwuwu");
    assert!(created[0].bootstrap, "сессия bootstrap, не тарифицируется");
    let deleted = fake.deleted.lock().expect("lock");
    assert!(
        deleted.contains(&"probe-session".to_string()),
        "своя сессия снесена: {deleted:?}"
    );
    let commands = fake.commands.lock().expect("lock");
    assert!(
        commands[0].contains("bash -s -- 'work/task-1'"),
        "ветка — аргумент скрипта: {}",
        &commands[0][..commands[0].len().min(120)]
    );
    assert!(
        commands[0].contains("BRANCH-PROBE main="),
        "текст скрипта едет как есть"
    );
}

#[tokio::test]
async fn undelivered_and_error_grammar() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Output(
        "noise line\nBRANCH-PROBE main=master form=local ahead=2\n".into(),
    )));
    let out = make_probe(fake).probe("Задачи uwuwu", "work/task-1").await;
    assert_eq!(
        out,
        BranchDelivery::Undelivered {
            ahead: 2,
            form: "local".to_string(),
            main: "master".to_string(),
        }
    );

    let fake = Arc::new(FakeGateway::new(ShellOutcome::Output(
        "BRANCH-PROBE error=fetch\n".into(),
    )));
    match make_probe(fake).probe("Задачи uwuwu", "work/task-1").await {
        BranchDelivery::Unknown { reason } => assert_eq!(reason, "fetch"),
        other => panic!("error=fetch обязан в Unknown, получено {other:?}"),
    }
}

#[tokio::test]
async fn unknown_branches_fail_closed() {
    // create-fail
    let mut fake = FakeGateway::new(ShellOutcome::None);
    fake.create_fails = true;
    match make_probe(Arc::new(fake))
        .probe("Задачи uwuwu", "work/task-1")
        .await
    {
        BranchDelivery::Unknown { reason } => {
            assert!(
                reason.contains("create failed"),
                "причина названа: {reason}"
            )
        }
        other => panic!("create-fail — Unknown, получено {other:?}"),
    }
    // shell упал
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Err("transport".into())));
    match make_probe(fake.clone())
        .probe("Задачи uwuwu", "work/task-1")
        .await
    {
        BranchDelivery::Unknown { reason } => {
            assert!(reason.contains("shell failed"), "причина названа: {reason}");
            assert!(
                fake.deleted
                    .lock()
                    .expect("lock")
                    .contains(&"probe-session".to_string()),
                "сессия снесена и при падении shell"
            );
        }
        other => panic!("shell-fail — Unknown, получено {other:?}"),
    }
    // shell без вывода (дедлайн)
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    match make_probe(fake).probe("Задачи uwuwu", "work/task-1").await {
        BranchDelivery::Unknown { reason } => {
            assert!(reason.contains("no output"), "причина названа: {reason}")
        }
        other => panic!("пустой shell — Unknown, получено {other:?}"),
    }
    // вывод не парсится
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Output("hello\n".into())));
    match make_probe(fake).probe("Задачи uwuwu", "work/task-1").await {
        BranchDelivery::Unknown { reason } => {
            assert_eq!(reason, "unparseable probe output")
        }
        other => panic!("мусорный вывод — Unknown, получено {other:?}"),
    }
    // нет контекста доски
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    match make_probe(fake.clone())
        .probe("Чужая доска", "work/task-1")
        .await
    {
        BranchDelivery::Unknown { reason } => {
            assert!(reason.contains("no delivery probe context"), "{reason}")
        }
        other => panic!("нет контекста — Unknown, получено {other:?}"),
    }
    assert!(
        fake.created.lock().expect("lock").is_empty(),
        "без контекста сессия не создаётся"
    );
}

#[tokio::test]
async fn self_reap_deletes_only_stale_idle_probe_sessions() {
    let title = branch_probe_title("Задачи uwuwu");
    let stale_after = DEADLINE + REAP_MARGIN_MS;
    let mut fake = FakeGateway::new(ShellOutcome::Output(
        "BRANCH-PROBE main=master form=remote ahead=0\n".into(),
    ));
    fake.list = vec![
        FakeGateway::session("busy-1", &title, NOW - 500_000, true),
        FakeGateway::session("fresh-1", &title, NOW - 1_000, false),
        FakeGateway::session("stale-1", &title, NOW - 500_000, false),
        FakeGateway::session("foreign-1", "env-gc Задачи uwuwu", NOW - 500_000, false),
    ];
    // предикат напрямую — все три ветки таблицы
    assert!(
        !reapable(&fake.list[0], &title, NOW, stale_after),
        "busy не тронута"
    );
    assert!(
        !reapable(&fake.list[1], &title, NOW, stale_after),
        "свежая не тронута"
    );
    assert!(
        reapable(&fake.list[2], &title, NOW, stale_after),
        "старая idle сносится"
    );

    let fake = Arc::new(fake);
    let out = make_probe(fake.clone())
        .probe("Задачи uwuwu", "work/task-1")
        .await;
    assert_eq!(out, BranchDelivery::Delivered);
    let deleted = fake.deleted.lock().expect("lock");
    assert!(
        deleted.contains(&"stale-1".to_string()),
        "утёкшая снесена: {deleted:?}"
    );
    assert!(!deleted.contains(&"busy-1".to_string()), "busy не тронута");
    assert!(
        !deleted.contains(&"fresh-1".to_string()),
        "свежая не тронута"
    );
    assert!(
        !deleted.contains(&"foreign-1".to_string()),
        "чужой титул не тронут"
    );
}

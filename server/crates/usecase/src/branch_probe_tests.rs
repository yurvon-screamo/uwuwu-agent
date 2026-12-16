//! Пины пробы доставки (#2610, S1): адаптер на фейковом шлюзе —
//! достижимость Delivered через прод-канал, Unknown-ветки, self-reap.
use super::*;
#[path = "branch_probe_tests/fake.rs"]
mod fake;
use fake::{FakeGateway, FixedClock, ShellOutcome};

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
        commands[0].contains("probe 'work/task-1'"),
        "ветка — аргумент скрипта bash -c (#2705): {}",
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

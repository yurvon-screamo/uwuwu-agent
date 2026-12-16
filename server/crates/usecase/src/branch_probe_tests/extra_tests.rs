//! Дополнительные пины пробы (#2708): undelivered/fetch и
//! env-фолбэк. Вынесены из branch_probe_tests.rs под канон 200.

use super::super::fake::{FakeGateway, ShellOutcome};
use super::super::{make_probe, queue_to_main, HEX};
use crate::ports::{BranchDelivery, BranchDeliveryProbe};
use std::sync::Arc;

#[tokio::test]
async fn undelivered_and_fetch_failure() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "2\n", "fatal: malformed object name\n"]);
    let out = make_probe(fake)
        .probe("Задачи uwuwu", "work/task-1", 1)
        .await;
    assert_eq!(
        out,
        BranchDelivery::Undelivered {
            ahead: 2,
            form: "remote".to_string(),
            main: "master".to_string(),
        }
    );

    // fetch упал по-настоящему: remote-форма не судится, локальная —
    // судится по имеющемуся remote-tracking (#2708 follow-up).
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    fake.queue_outputs(&[
        "fatal: unable to connect\n",
        "refs/remotes/origin/master\n",
        HEX,
        HEX,
        "2\n",
    ]);
    let out = make_probe(fake)
        .probe("Задачи uwuwu", "work/task-1", 1)
        .await;
    assert_eq!(
        out,
        BranchDelivery::Undelivered {
            ahead: 2,
            form: "local".to_string(),
            main: "master".to_string(),
        },
        "fetch-провал: вердикт по локальной форме"
    );

    // fetch с шумом (SSH host-key warning), но без маркеров ошибки —
    // цепочка продолжается и доходит до вердикта (#2708 follow-up).
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    fake.queue_outputs(&[
        "Warning: Permanently added 'host' (ED25519) to the list of known hosts.\n",
    ]);
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "0\n", HEX, "0\n"]);
    let out = make_probe(fake)
        .probe("Задачи uwuwu", "work/task-1", 1)
        .await;
    assert_eq!(
        out,
        BranchDelivery::Delivered,
        "шум fetch не блокирует пробу"
    );
}

#[tokio::test]
async fn env_fallback_when_branch_absent_from_board_checkout() {
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    // Попытка в чекауте доски: рефы ветки нет ни в одной форме.
    queue_to_main(&fake);
    fake.queue_outputs(&[
        "fatal: Needed a single revision\n",
        "fatal: Needed a single revision\n",
    ]);
    // Env-репо задачи: ветка есть, ahead=3 по remote.
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "3\n", "fatal: Needed a single revision\n"]);
    let out = make_probe(fake.clone())
        .probe("Задачи uwuwu", "btb-1871", 42)
        .await;
    assert_eq!(
        out,
        BranchDelivery::Undelivered {
            ahead: 3,
            form: "remote".to_string(),
            main: "master".to_string(),
        },
        "фолбэк в env-репо дал вердикт"
    );
    let created = fake.created.lock().expect("lock");
    let dirs: Vec<&str> = created.iter().map(|s| s.directory.as_str()).collect();
    assert_eq!(
        dirs,
        vec!["/srv/checkout", "/srv/env/42/repo"],
        "сначала чекаут доски, затем env-репо строки"
    );
}

#[tokio::test]
async fn env_fallback_when_board_fetch_fails() {
    // Живой случай #1871: fetch в чекауте доски — 403 по кредам;
    // env-репо с другим remote ходит и даёт вердикт.
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    // Доска: fetch 403 → remote пропущена, локальной ветки нет → NoBranch.
    fake.queue_outputs(&[
        "fatal: unable to access 'https://gitlab.example/x.git/': returned error: 403\n",
        "refs/remotes/origin/master\n",
        HEX,
        "fatal: Needed a single revision\n",
    ]);
    queue_to_main(&fake);
    fake.queue_outputs(&[HEX, "0\n", HEX, "0\n"]);
    let out = make_probe(fake.clone())
        .probe("Задачи uwuwu", "btb-1871", 1871)
        .await;
    assert_eq!(out, BranchDelivery::Delivered, "env-репо довёл пробу");
    let created = fake.created.lock().expect("lock");
    let dirs: Vec<&str> = created.iter().map(|s| s.directory.as_str()).collect();
    assert_eq!(dirs, vec!["/srv/checkout", "/srv/env/1871/repo"]);
}

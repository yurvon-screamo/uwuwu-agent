//! Пин экранирования имени ветки в команде пробы (#2610, тестёр):
//! имя из ячейки Branch едет аргументом скрипта в run_shell на
//! исполнителе — кавычка в имени не должна ломать shell-контракт и
//! давать точку инъекции команды. Отдельный файл: родительский
//! branch_probe_tests.rs у канона 200 строк вплотную (199).

use super::super::fake::{FakeGateway, ShellOutcome};
use super::super::make_probe;
use crate::ports::{BranchDelivery, BranchDeliveryProbe};
use std::sync::Arc;

#[tokio::test]
async fn probe_command_quotes_branch_with_shell_metachars() {
    // Arrange: ветка с кавычкой и `;` — попытка выйти из кавычек в shell.
    let fake = Arc::new(FakeGateway::new(ShellOutcome::Output(
        "BRANCH-PROBE main=master form=remote ahead=0\n".into(),
    )));
    let probe = make_probe(fake.clone());

    // Act
    let out = probe.probe("Задачи uwuwu", "work/a'b;touch-marker").await;

    // Assert: проба дошла до исхода, а ветка в команде экранирована.
    assert_eq!(out, BranchDelivery::Delivered, "ahead=0 — доставлено");
    let commands = fake.commands.lock().expect("lock");
    assert_eq!(commands.len(), 1, "shell вызван ровно раз");
    // Форма команды — bash -c с одинарными кавычками (#2705): heredoc
    // под fish-shell исполнителя не парсится вовсе, проба дохла.
    let quoted = "probe 'work/a'\\''b;touch-marker'";
    assert!(
        commands[0].contains(quoted),
        "кавычка ветки экранирована как '\\'': {}",
        &commands[0][..commands[0].len().min(140)]
    );
    assert!(
        !commands[0].contains("'work/a'b;touch-marker'"),
        "сырой breakout из кавычек недопустим: {}",
        &commands[0][..commands[0].len().min(140)]
    );
    assert!(
        commands[0].starts_with("bash -c '"),
        "команда — bash -c со скриптом в одинарных кавычках: {}",
        &commands[0][..commands[0].len().min(140)]
    );
    assert!(
        !commands[0].contains("<<'UWUWU_BRANCH_PROBE_EOF'"),
        "heredoc в команде пробы недопустим (fish-парсер, #2705)"
    );
}

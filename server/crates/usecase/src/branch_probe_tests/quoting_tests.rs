//! Пин shell-контракта примитивной цепочки пробы (#2708):
//! команды едут без кавычек (fish/bash/PowerShell одинаково), а
//! имя ветки с shell-метасимволами проба отклоняет честным
//! Unknown, не вызывая shell вовсе. Отдельный файл: родительский
//! branch_probe_tests.rs у канона 200 строк вплотную.

use super::super::fake::{FakeGateway, ShellOutcome};
use super::super::make_probe;
use crate::ports::{BranchDelivery, BranchDeliveryProbe};
use std::sync::Arc;

#[tokio::test]
async fn probe_rejects_shell_unsafe_branch_without_shell_call() {
    // Arrange: ветка с кавычкой и `;` — попытка выйти из кавычек.
    let fake = Arc::new(FakeGateway::new(ShellOutcome::None));
    let probe = make_probe(fake.clone());

    // Act
    let out = probe
        .probe("Задачи uwuwu", "work/a'b;touch-marker", 1, None)
        .await;

    // Assert: Unknown с названной причиной, shell не вызывался.
    match out {
        BranchDelivery::Unknown { reason } => {
            assert!(reason.contains("shell-safe"), "причина названа: {reason}")
        }
        other => panic!("unsafe-ветка обязана в Unknown, получено {other:?}"),
    }
    assert!(
        fake.commands.lock().expect("lock").is_empty(),
        "shell не вызывался"
    );
    assert!(
        fake.created.lock().expect("lock").is_empty(),
        "сессия не создавалась"
    );
}
